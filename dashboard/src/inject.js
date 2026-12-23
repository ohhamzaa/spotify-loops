// Spotify Loops bridge: runs inside the Spotify desktop app. Spotify Loops puts it there itself
// (no Spicetify needed). It finds the app's own internal "Platform" object (the thing Spotify's UI
// uses to play music), then takes commands from Spotify Loops / the MCP server over a local WebSocket.
(function spotifyLoops() {
  if (window.__spotifyLoops) return;
  window.__spotifyLoops = true;

  const PORTS = [4774, 4775, 4776, 4777, 4778]; // engine + MCP servers each take the first free one
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const fmt = (ms) => { const s = Math.floor((ms || 0) / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; };

  // ── find Spotify's Platform object ──
  // The React tree passes it down through a context provider; look for an object with getRegistry().
  // (If Spicetify is installed it already captured it, so take that.)
  const isPlatform = (v) => v && typeof v === "object" && typeof v.getRegistry === "function" && typeof v.getHistory === "function";
  function findPlatform() {
    if (isPlatform(window.Spicetify?._platform)) return window.Spicetify._platform;
    const roots = [document.getElementById("main"), document.body, ...document.querySelectorAll("body > div")].filter(Boolean);
    for (const el of roots) {
      const key = Object.keys(el).find((k) => k.startsWith("__reactContainer$") || k.startsWith("__reactFiber$"));
      if (!key) continue;
      let start = el[key];
      start = start?.stateNode?.current ?? start;
      const stack = [start];
      let n = 0;
      while (stack.length && n++ < 200000) {
        const f = stack.pop();
        if (!f) continue;
        const p = f.memoizedProps;
        if (p) {
          if (isPlatform(p.value)) return p.value;
          if (isPlatform(p.platform)) return p.platform;
          if (isPlatform(p.value?.platform)) return p.value.platform;
        }
        if (f.sibling) stack.push(f.sibling);
        if (f.child) stack.push(f.child);
      }
    }
    return null;
  }
  // Same expansion Spicetify does: getX() → X, plus every "...API" service in the registry.
  function expand(raw) {
    const P = {};
    for (const k of Object.keys(raw)) {
      const getter = k.startsWith("get") && typeof raw[k] === "function";
      try { P[getter ? k.slice(3) : k] = getter ? raw[k]() : raw[k]; } catch {}
    }
    try {
      for (const [sym] of P.Registry._map.entries()) {
        const name = sym?.description;
        if (typeof name === "string" && name.endsWith("API") && !(name in P)) { try { P[name] = P.Registry.resolve(sym); } catch {} }
      }
    } catch {}
    return P;
  }

  let P = null, tries = 0;
  function wait() {
    tries++;
    const raw = findPlatform();
    if (raw) { const x = expand(raw); if (x.PlayerAPI) { P = x; start(); return; } }
    setTimeout(wait, 400);
  }
  setTimeout(wait, 0); // after the rest of this file has loaded

  // ── player state ──
  const API = () => P.PlayerAPI;
  const ps = () => API().getState?.() ?? API()._state;
  const item = () => ps()?.item ?? ps()?.track;
  const isPlaying = () => { const s = ps(); return !!s && !s.isPaused; };
  const progress = () => {
    const s = ps();
    if (!s) return 0;
    return (s.positionAsOfTimestamp ?? 0) + (isPlaying() && s.timestamp ? Date.now() - s.timestamp : 0);
  };
  const ctxUri = () => ps()?.context?.uri;
  const repeatMode = () => ps()?.repeat ?? 0;
  const shuffleOn = () => !!(ps()?.shuffle);
  const volume = () => P.PlaybackAPI?._volume ?? P.PlaybackAPI?.getVolume?.() ?? 0;
  const imgUrl = (u) => (u && u.startsWith("spotify:image:") ? `https://i.scdn.co/image/${u.slice(14)}` : u || "");
  function state() {
    const it = item();
    if (!it) return { playing: false, nothing_loaded: true };
    const m = it.metadata || {};
    const durMs = ps()?.duration ?? it.duration?.milliseconds ?? 0;
    const rep = repeatMode();
    return {
      position_ms: Math.round(progress()),
      duration_ms: durMs,
      art: imgUrl(m.image_url ?? m.image_large_url ?? it.images?.[0]?.url),
      title: m.title ?? it.name,
      artist: m.artist_name ?? it.artists?.map((a) => a.name).join(", "),
      album: m.album_title ?? it.album?.name,
      uri: it.uri,
      context: ctxUri(),
      playing: isPlaying(),
      position: fmt(progress()),
      duration: fmt(durMs),
      volume: Math.round(volume() * 100),
      shuffle: shuffleOn(),
      repeat: ["off", "context", "track"][rep] ?? rep,
      liked: m["collection.in_collection"] === "true",
    };
  }
  async function until(test, ms = 2500) {
    const end = Date.now() + ms;
    while (Date.now() < end) { try { if (test()) break; } catch {} await sleep(40); }
    return state();
  }

  // ── search (Spotify's own GraphQL "searchDesktop" query, through the app's loader) ──
  // The query hash lives in Spotify's search page code; read it from there so updates don't break it.
  const hashes = {};
  async function queryDef(name, files) {
    if (!hashes[name]) {
      for (const f of files) {
        try {
          const src = await (await fetch(f)).text();
          const m = src.match(new RegExp(`"${name}","query","([0-9a-f]{64})"`));
          if (m) { hashes[name] = m[1]; break; }
        } catch {}
      }
    }
    return hashes[name] ? { name, operation: "query", sha256Hash: hashes[name], value: null } : null;
  }
  function pickArt(srcs) {
    if (!Array.isArray(srcs) || !srcs.length) return undefined;
    const ok = srcs.filter((x) => x?.url).sort((a, b) => (a.width || 999) - (b.width || 999));
    return imgUrl((ok.find((x) => (x.width || 999) >= 64) ?? ok[ok.length - 1])?.url);
  }
  // Walk any response shape and keep things that look like Spotify items.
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
    const diag = {};
    let hits = [];
    const def = await queryDef("searchDesktop", ["/xpui-routes-search.js", "/xpui-modules.js"]);
    if (def && P.GraphQLLoader) {
      try {
        const raw = await P.GraphQLLoader(def, {
          searchTerm: q, offset: 0, limit: 20, numberOfTopResults: 5, includeAudiobooks: false,
          includeArtistHasConcertsField: false, includePreReleases: false, includeLocalConcertsField: false, includeAuthors: false,
        });
        hits = collect(raw?.data ?? raw, type);
        if (!hits.length) diag.graphql = JSON.stringify(raw)?.slice(0, 300);
      } catch (e) { diag.graphql = "threw: " + String(e?.message ?? e).slice(0, 300); }
    } else diag.graphql = "search query not found";
    if (!hits.length) {
      // Fallback: the app's own authenticated request client.
      try {
        const cosmos = P.Registry.resolve(Symbol.for("Cosmos"));
        const raw = await cosmos.get(`https://api.spotify.com/v1/search?q=${encodeURIComponent(q)}&type=${type}&limit=${limit}`);
        hits = collect(raw?.body ?? raw, type);
        if (!hits.length) diag.cosmos = JSON.stringify(raw)?.slice(0, 300);
      } catch (e) { diag.cosmos = "threw: " + String(e?.message ?? e).slice(0, 300); }
      if (!hits.length) throw new Error("Search failed: " + JSON.stringify(diag));
    }
    return hits.slice(0, Math.max(1, Math.min(limit, 20)));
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
  const username = () => P.initialUser?.username ?? P.Session?.username ?? P.username;

  // ── commands ──
  const cmds = {
    state: async () => state(),
    async play(a) {
      if (a.liked) a.uri = `spotify:user:${username()}:collection`;
      if (!a.uri && !a.query) { await API().resume(); return until(() => isPlaying()); }
      const uri = await resolve(a);
      if (a.shuffle !== undefined) await API().setShuffle(!!a.shuffle);
      await API().play({ uri }, {}, {});
      const st = await until(() => isPlaying() && (item()?.uri === uri || ctxUri() === uri));
      return { started: uri, ...st };
    },
    pause: async () => { await API().pause(); return until(() => !isPlaying()); },
    resume: async () => { await API().resume(); return until(() => isPlaying()); },
    toggle: async () => { const was = isPlaying(); await (was ? API().pause() : API().resume()); return until(() => isPlaying() !== was); },
    next: async () => { const u = item()?.uri; await API().skipToNext(); return until(() => item()?.uri !== u); },
    // Past ~3s, "back" restarts the song; before that it goes to the previous track.
    previous: async () => {
      const u = item()?.uri, restart = progress() > 3000;
      await API().skipToPrevious();
      return until(() => (restart ? progress() < 1500 : item()?.uri !== u), 1500);
    },
    seek: async (a) => { await API().seekTo(Math.max(0, a.seconds * 1000)); await sleep(120); return state(); },
    volume: async (a) => { await P.PlaybackAPI.setVolume(Math.max(0, Math.min(100, a.percent)) / 100); await sleep(80); return state(); },
    shuffle: async (a) => { await API().setShuffle(!!a.on); return until(() => shuffleOn() === !!a.on, 1000); },
    repeat: async (a) => { const v = { off: 0, context: 1, track: 2 }[a.mode] ?? 0; await API().setRepeat(v); return until(() => repeatMode() === v, 1000); },
    search: (a) => search(a.query, a.type || "track", a.limit || 5),
    async queue_add(a) { const uri = await resolve(a); await API().addToQueue([{ uri }]); return { queued: uri }; },
    async queue() {
      const q = API()._queue?._state ?? API()._queue?._queue ?? (await API().getQueue?.());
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
      const root = await P.RootlistAPI.getContents();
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
      on ? await P.LibraryAPI.add({ uris: [uri] }) : await P.LibraryAPI.remove({ uris: [uri] });
      await sleep(150);
      return { uri, liked: on };
    },
    async open(a) {
      if (a.search) { P.History.push(`/search/${encodeURIComponent(a.search)}`); return { opened: "search" }; }
      const uri = toUri(a);
      const [, type, id] = uri.split(":");
      P.History.push(uri.includes(":collection") ? "/collection/tracks" : `/${type}/${id}`);
      return { opened: uri };
    },
    // Which bridge is this (the dashboard shows it).
    hello: async () => ({ bridge: "spotify-loops", ready: !!P, version: P?.version }),
    // Troubleshooting: what the platform search sees.
    diag: async () => ({
      ready: !!P, tries,
      apis: P ? Object.keys(P).filter((k) => k.endsWith("API")) : [],
    }),
  };

  // ── connection ──
  const open = new Map();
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
        if (!P && msg.cmd !== "diag" && msg.cmd !== "hello") throw new Error("Spotify is still starting up");
        ws.send(JSON.stringify({ id: msg.id, ok: true, result: (await fn(msg.args || {})) ?? null }));
      } catch (e) {
        ws.send(JSON.stringify({ id: msg.id, ok: false, error: String(e?.message ?? e) }));
      }
    };
    ws.onclose = () => open.delete(port);
    ws.onerror = () => {};
  }
  // Only connect once the player is found: to the engine, "connected" means "ready to play".
  function start() {
    const tick = () => PORTS.forEach(connect);
    tick();
    setInterval(tick, 2000);
  }
})();
