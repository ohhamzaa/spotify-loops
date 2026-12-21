// spotify-mcp bridge — runs inside the Spotify desktop app (Spicetify extension).
// Connects to the local Spotify MCP server over WebSocket and runs its commands on the app's own player.
(function bridge() {
  const S = window.Spicetify;
  if (!S?.Player?.playUri || !S?.Platform?.History) return setTimeout(bridge, 300);

  const PORTS = [4774, 4775, 4776, 4777, 4778]; // each running MCP server takes the first free one
  const open = new Map();
  const P = S.Player;
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const fmt = (ms) => { const s = Math.floor((ms || 0) / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; };

  // ── state ──
  // PlayerAPI.getState() is the app's live player state; Spicetify.Player.data can go stale.
  const ps = () => S.Platform.PlayerAPI?.getState?.() ?? P.data;
  const item = () => ps()?.item ?? ps()?.track;
  const isPlaying = () => { const s = ps(); return s && "isPaused" in s ? !s.isPaused : P.isPlaying(); };
  const progress = () => {
    const s = ps();
    if (s?.positionAsOfTimestamp == null) return P.getProgress();
    return s.positionAsOfTimestamp + (isPlaying() && s.timestamp ? Date.now() - s.timestamp : 0);
  };
  const ctxUri = () => ps()?.context?.uri ?? ps()?.context_uri;
  function state() {
    const it = item();
    if (!it) return { playing: false, nothing_loaded: true };
    const m = it.metadata || {};
    const rep = P.getRepeat?.();
    const img = m.image_url ?? m.image_large_url ?? it.images?.[0]?.url ?? "";
    const durMs = ps()?.duration ?? it.duration?.milliseconds ?? P.getDuration();
    return {
      position_ms: Math.round(progress()),
      duration_ms: durMs,
      art: img.startsWith("spotify:image:") ? `https://i.scdn.co/image/${img.slice(14)}` : img,
      title: m.title ?? it.name,
      artist: m.artist_name ?? it.artists?.map((a) => a.name).join(", "),
      album: m.album_title ?? it.album?.name,
      uri: it.uri,
      context: ctxUri(),
      playing: isPlaying(),
      position: fmt(progress()),
      duration: fmt(durMs),
      volume: Math.round((P.getVolume?.() ?? 0) * 100),
      shuffle: P.getShuffle?.(),
      repeat: ["off", "context", "track"][rep] ?? rep,
      liked: P.getHeart?.(),
    };
  }
  async function until(test, ms = 2500) {
    const end = Date.now() + ms;
    while (Date.now() < end) { try { if (test()) break; } catch {} await sleep(40); }
    return state();
  }

  // ── search: walk any response shape, keep things that look like spotify items ──
  // Smallest cover that's still sharp at ~64px (lists) — keeps image downloads tiny.
  function pickArt(srcs) {
    if (!Array.isArray(srcs) || !srcs.length) return undefined;
    const ok = srcs.filter((x) => x?.url).sort((a, b) => (a.width || 999) - (b.width || 999));
    const u = (ok.find((x) => (x.width || 999) >= 64) ?? ok[ok.length - 1])?.url;
    return u?.startsWith("spotify:image:") ? `https://i.scdn.co/image/${u.slice(14)}` : u;
  }
  function collect(root, type) {
    const out = [], seen = new Set();
    (function walk(o, depth) {
      if (!o || typeof o !== "object" || depth > 14) return;
      if (Array.isArray(o)) { for (const x of o) walk(x, depth + 1); return; }
      const uri = o.uri;
      if (typeof uri === "string" && /^spotify:(track|album|playlist|artist|episode|show):/.test(uri)) {
        const t = uri.split(":")[1];
        const name = o.name ?? o.profile?.name;
        if (name && (!type || t === type) && !seen.has(uri)) {
          seen.add(uri);
          const by = o.artists?.items?.map((a) => a.profile?.name) ?? o.artists?.map?.((a) => a.name)
            ?? [o.ownerV2?.data?.name ?? o.owner?.display_name ?? o.owner?.name].filter(Boolean);
          const dur = o.duration?.totalMilliseconds ?? o.trackDuration?.totalMilliseconds ?? o.duration_ms;
          const art = pickArt(o.albumOfTrack?.coverArt?.sources ?? o.coverArt?.sources ?? o.album?.images ?? o.images ?? o.visuals?.avatarImage?.sources);
          out.push({ type: t, name, by: (by || []).filter(Boolean).join(", "), album: o.albumOfTrack?.name ?? o.album?.name, uri, duration_ms: dur, art });
        }
      }
      for (const k in o) walk(o[k], depth + 1);
    })(root, 0);
    return out;
  }
  async function search(q, type = "track", limit = 5) {
    const G = S.GraphQL, D = G?.Definitions;
    const vars = {
      searchTerm: q, query: q, offset: 0, limit: 20, numberOfTopResults: 5, includeAudiobooks: false,
      includeArtistHasConcertsField: false, includePreReleases: false, includeLocalConcertsField: false, includeAuthors: false,
    };
    const diag = {};
    let hits = [];
    for (const name of ["searchDesktop", "searchModalResults", "searchSuggestions"]) {
      if (!D?.[name]) continue;
      try {
        const raw = await G.Request(D[name], vars);
        hits = collect(raw?.data ?? raw, type);
        if (hits.length) break;
        diag[name] = JSON.stringify(raw)?.slice(0, 300);
      } catch (e) { diag[name] = "threw: " + String(e?.message ?? e).slice(0, 300); }
    }
    if (!hits.length) {
      try {
        const raw = await S.CosmosAsync.get(`https://api.spotify.com/v1/search?q=${encodeURIComponent(q)}&type=${type}&limit=${limit}`);
        hits = collect(raw, type);
        if (!hits.length) diag.cosmos = JSON.stringify(raw)?.slice(0, 300);
      } catch (e) { diag.cosmos = "threw: " + String(e?.message ?? e).slice(0, 300); }
      if (!hits.length) throw new Error("Search failed: " + JSON.stringify(diag));
    }
    hits = hits.slice(0, Math.max(1, Math.min(limit, 20)));
    // Search results often lack the song length; look it up per track (in parallel).
    if (D?.getTrack) {
      await Promise.all(hits.filter((h) => h.type === "track" && (!h.duration_ms || !h.art)).map(async (h) => {
        try {
          const t = (await G.Request(D.getTrack, { uri: h.uri }))?.data?.trackUnion;
          h.duration_ms ??= t?.duration?.totalMilliseconds;
          h.art ??= pickArt(t?.albumOfTrack?.coverArt?.sources);
        } catch {}
      }));
    }
    return hits;
  }

  function toUri(a) {
    let u = (a.uri || "").trim();
    const m = u.match(/open\.spotify\.com\/(?:intl-[a-z-]+\/)?(track|album|playlist|artist|episode|show)\/([A-Za-z0-9]+)/);
    if (m) u = `spotify:${m[1]}:${m[2]}`;
    return u;
  }
  async function resolve(a, def = "track") {
    if (a.uri) return toUri(a);
    if (!a.query) throw new Error("Give a query or a uri.");
    const hit = (await search(a.query, a.type || def, 1))[0];
    if (!hit) throw new Error(`Nothing found for "${a.query}".`);
    return hit.uri;
  }

  // ── commands ──
  const cmds = {
    state: async () => state(),

    async play(a) {
      if (a.liked) a.uri = `spotify:user:${S.Platform.username}:collection`;
      if (!a.uri && !a.query) { await P.play(); return until(() => isPlaying()); }
      const uri = await resolve(a);
      if (a.shuffle !== undefined) P.setShuffle(!!a.shuffle);
      await P.playUri(uri);
      const st = await until(() => isPlaying() && (item()?.uri === uri || ctxUri() === uri));
      return { started: uri, ...st };
    },
    pause: async () => { await P.pause(); return until(() => !isPlaying()); },
    toggle: async () => { const was = isPlaying(); await P.togglePlay(); return until(() => isPlaying() !== was); },
    next: async () => { const u = item()?.uri; await P.next(); return until(() => item()?.uri !== u); },
    // Past ~3s, "back" restarts the song; before that it goes to the previous track.
    previous: async () => {
      const u = item()?.uri, restart = progress() > 3000;
      await P.back();
      return until(() => (restart ? progress() < 1500 : item()?.uri !== u), 1500);
    },
    seek: async (a) => { P.seek(Math.max(0, a.seconds * 1000)); await sleep(120); return state(); },
    volume: async (a) => { P.setVolume(Math.max(0, Math.min(100, a.percent)) / 100); await sleep(80); return state(); },
    shuffle: async (a) => { P.setShuffle(!!a.on); return until(() => P.getShuffle() === !!a.on, 1000); },
    repeat: async (a) => { const v = { off: 0, context: 1, track: 2 }[a.mode] ?? 0; P.setRepeat(v); return until(() => P.getRepeat() === v, 1000); },

    search: (a) => search(a.query, a.type || "track", a.limit || 5),

    async queue_add(a) {
      const uri = await resolve(a);
      if (S.Platform.PlayerAPI?.addToQueue) await S.Platform.PlayerAPI.addToQueue([{ uri }]);
      else await S.addToQueue([{ uri }]);
      return { queued: uri };
    },
    async queue() {
      const q = S.Queue ?? (await S.Platform.PlayerAPI?.getQueue?.());
      const next = (q?.nextTracks ?? q?.nextUp ?? []).filter((t) => !t.contextTrack?.uri?.startsWith("spotify:delimiter"));
      return {
        now: state(),
        next: next.slice(0, 20).map((t) => {
          const c = t.contextTrack ?? t, m = c.metadata ?? {};
          return { title: m.title ?? c.name, artist: m.artist_name, uri: c.uri, from: t.provider };
        }),
      };
    },
    async playlists() {
      const root = await S.Platform.RootlistAPI.getContents();
      const out = [];
      (function walk(items, folder) {
        for (const it of items || []) {
          if (it.type === "folder") walk(it.items, it.name);
          else if (it.uri) out.push({ name: it.name, uri: it.uri, folder, tracks: it.totalLength ?? it.length });
        }
      })(root?.items ?? root, undefined);
      return out;
    },
    async like(a) {
      const uri = a.uri ? toUri(a) : item()?.uri;
      if (!uri) throw new Error("Nothing playing to like.");
      const on = a.on !== false;
      const L = S.Platform.LibraryAPI;
      if (L?.add) { on ? await L.add({ uris: [uri] }) : await L.remove({ uris: [uri] }); }
      else if (uri === item()?.uri && P.getHeart() !== on) P.toggleHeart();
      await sleep(150);
      return { uri, liked: on };
    },
    async open(a) {
      if (a.search) { S.Platform.History.push(`/search/${encodeURIComponent(a.search)}`); return { opened: "search" }; }
      const uri = toUri(a);
      const [, type, id] = uri.split(":");
      if (uri.includes(":collection")) S.Platform.History.push("/collection/tracks");
      else S.Platform.History.push(`/${type}/${id}`);
      return { opened: uri };
    },
  };

  // ── connection ──
  function connect(port) {
    if (open.has(port)) return;
    let ws;
    try { ws = new WebSocket(`ws://127.0.0.1:${port}`); } catch { return; }
    open.set(port, ws);
    ws.onmessage = async (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch { return; }
      try {
        const fn = cmds[msg.cmd];
        if (!fn) throw new Error(`unknown command ${msg.cmd}`);
        ws.send(JSON.stringify({ id: msg.id, ok: true, result: (await fn(msg.args || {})) ?? null }));
      } catch (e) {
        ws.send(JSON.stringify({ id: msg.id, ok: false, error: String(e?.message ?? e) }));
      }
    };
    ws.onclose = () => open.delete(port);
    ws.onerror = () => {};
  }
  const tick = () => PORTS.forEach(connect);
  tick();
  setInterval(tick, 2000);
})();
