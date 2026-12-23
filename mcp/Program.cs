// Spotify MCP server (stdio) that drives the real Spotify desktop app.
//  - Bridge: the Spotify Loops script inside the app (dashboard/src/inject.js) connects here over a local WebSocket and runs
//    commands on the app's own player (search, play anything, queue, like, volume...). No web API.
//  - Fallback: Windows media session (SMTC) for play/pause/skip/now-playing if the bridge isn't loaded.
using System.Collections.Concurrent;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Windows.Media;
using Windows.Media.Control;

var stdout = new StreamWriter(Console.OpenStandardOutput(), new UTF8Encoding(false)) { AutoFlush = true, NewLine = "\n" };
var stdin = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false));
var writeLock = new SemaphoreSlim(1);

async Task Send(JsonObject o)
{
    await writeLock.WaitAsync();
    try { await stdout.WriteLineAsync(o.ToJsonString()); } finally { writeLock.Release(); }
}

Bridge.Start();
var tools = Tools.All();

async Task Handle(JsonObject msg)
{
    var id = msg["id"]?.DeepClone();
    var method = (string?)msg["method"];
    if (id is null) return; // notification
    try
    {
        JsonNode result = method switch
        {
            "initialize" => new JsonObject
            {
                ["protocolVersion"] = msg["params"]?["protocolVersion"]?.DeepClone() ?? "2025-06-18",
                ["capabilities"] = new JsonObject { ["tools"] = new JsonObject() },
                ["serverInfo"] = new JsonObject { ["name"] = "spotify", ["version"] = "2.0.0" },
            },
            "ping" => new JsonObject(),
            "tools/list" => new JsonObject { ["tools"] = new JsonArray(tools.Values.Select(t => (JsonNode)t.Describe()).ToArray()) },
            "tools/call" => await CallTool(msg["params"]!.AsObject()),
            _ => throw new RpcError(-32601, $"Method not found: {method}"),
        };
        await Send(new JsonObject { ["jsonrpc"] = "2.0", ["id"] = id, ["result"] = result });
    }
    catch (RpcError e)
    {
        await Send(new JsonObject { ["jsonrpc"] = "2.0", ["id"] = id, ["error"] = new JsonObject { ["code"] = e.Code, ["message"] = e.Message } });
    }
    catch (Exception e)
    {
        await Send(new JsonObject { ["jsonrpc"] = "2.0", ["id"] = id, ["error"] = new JsonObject { ["code"] = -32603, ["message"] = e.Message } });
    }
}

async Task<JsonNode> CallTool(JsonObject p)
{
    var name = (string?)p["name"] ?? "";
    if (!tools.TryGetValue(name, out var tool)) throw new RpcError(-32602, $"Unknown tool: {name}");
    var args = p["arguments"] as JsonObject ?? new JsonObject();
    string text; bool isError = false;
    try
    {
        var r = await tool.Run(args);
        text = r is null ? "ok" : r.ToJsonString(new JsonSerializerOptions { WriteIndented = true, Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping });
    }
    catch (ToolError e) { text = e.Message; isError = true; }
    catch (Exception e) { text = $"{e.GetType().Name}: {e.Message}"; isError = true; }
    return new JsonObject
    {
        ["content"] = new JsonArray(new JsonObject { ["type"] = "text", ["text"] = text }),
        ["isError"] = isError,
    };
}

string? line;
while ((line = await stdin.ReadLineAsync()) != null)
{
    if (string.IsNullOrWhiteSpace(line)) continue;
    JsonObject msg;
    try { msg = JsonNode.Parse(line)!.AsObject(); } catch { continue; }
    _ = Task.Run(() => Handle(msg));
}
return 0;

// ───────────────────────────── errors ─────────────────────────────
class RpcError(int code, string message) : Exception(message) { public int Code { get; } = code; }
class ToolError(string message) : Exception(message);

// ───────────────────────────── in-app bridge (WebSocket server) ─────────────────────────────
static class Bridge
{
    // The extension tries all of these; each running MCP server instance takes the first free one.
    static readonly int[] Ports = [4774, 4775, 4776, 4777, 4778];
    static WebSocket? ws;
    static int nextId;
    static readonly ConcurrentDictionary<int, TaskCompletionSource<JsonNode?>> pending = new();
    static readonly SemaphoreSlim sendLock = new(1);
    public static int Port { get; private set; }

    public static bool Connected => ws?.State == WebSocketState.Open;

    public static void Start()
    {
        foreach (var p in Ports)
        {
            try
            {
                var l = new TcpListener(IPAddress.Loopback, p);
                l.Start();
                Port = p;
                _ = AcceptLoop(l);
                return;
            }
            catch (SocketException) { }
        }
    }

    static async Task AcceptLoop(TcpListener l)
    {
        while (true)
        {
            var c = await l.AcceptTcpClientAsync();
            _ = Serve(c);
        }
    }

    static async Task Serve(TcpClient c)
    {
        try
        {
            c.NoDelay = true;
            var ns = c.GetStream();
            var head = await ReadHeaders(ns);
            string? Header(string name) => head.Split("\r\n").Select(h => h.Split(':', 2))
                .FirstOrDefault(kv => kv.Length == 2 && kv[0].Trim().Equals(name, StringComparison.OrdinalIgnoreCase))?[1].Trim();

            var key = Header("Sec-WebSocket-Key");
            var origin = Header("Origin") ?? "";
            // Only the Spotify app may attach (blocks random web pages from hijacking the socket).
            bool allowed = origin.EndsWith(".spotify.com", StringComparison.OrdinalIgnoreCase) || origin.StartsWith("https://xpui", StringComparison.OrdinalIgnoreCase);
            if (key is null || !allowed)
            {
                await ns.WriteAsync(Encoding.ASCII.GetBytes("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
                Console.Error.WriteLine($"[bridge] rejected connection, origin='{origin}'");
                return;
            }
            var accept = Convert.ToBase64String(SHA1.HashData(Encoding.ASCII.GetBytes(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")));
            await ns.WriteAsync(Encoding.ASCII.GetBytes(
                $"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"));

            var sock = WebSocket.CreateFromStream(ns, new WebSocketCreationOptions { IsServer = true, KeepAliveInterval = TimeSpan.FromSeconds(20) });
            var old = ws;
            ws = sock;
            old?.Abort();
            await ReadLoop(sock);
        }
        catch (Exception e) { Console.Error.WriteLine($"[bridge] {e.Message}"); }
        finally { c.Dispose(); }
    }

    static async Task<string> ReadHeaders(NetworkStream ns)
    {
        var buf = new List<byte>(1024);
        var one = new byte[1];
        while (buf.Count < 16384)
        {
            if (await ns.ReadAsync(one) == 0) break;
            buf.Add(one[0]);
            int n = buf.Count;
            if (n >= 4 && buf[n - 4] == '\r' && buf[n - 3] == '\n' && buf[n - 2] == '\r' && buf[n - 1] == '\n') break;
        }
        return Encoding.ASCII.GetString(buf.ToArray());
    }

    static async Task ReadLoop(WebSocket sock)
    {
        var buf = new byte[64 * 1024];
        var ms = new MemoryStream();
        while (sock.State == WebSocketState.Open)
        {
            var r = await sock.ReceiveAsync(buf, CancellationToken.None);
            if (r.MessageType == WebSocketMessageType.Close) break;
            ms.Write(buf, 0, r.Count);
            if (!r.EndOfMessage) continue;
            var text = Encoding.UTF8.GetString(ms.GetBuffer(), 0, (int)ms.Length);
            ms.SetLength(0);
            try
            {
                var msg = JsonNode.Parse(text)!.AsObject();
                var id = (int)msg["id"]!;
                if (!pending.TryGetValue(id, out var tcs)) continue;
                if ((bool?)msg["ok"] == true) tcs.TrySetResult(msg["result"]?.DeepClone());
                else tcs.TrySetException(new ToolError((string?)msg["error"] ?? "Spotify returned an error."));
            }
            catch { }
        }
    }

    /// Make sure Spotify is running and the in-app bridge has connected.
    public static async Task<bool> WaitConnected(int ms)
    {
        if (Connected) return true;
        if (Port == 0) return false;
        if (Local.EnsureRunning()) ms = Math.Max(ms, 15000); // cold start takes a few seconds
        var sw = Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < ms)
        {
            await Task.Delay(100);
            if (Connected) return true;
        }
        return false;
    }

    public static async Task<JsonNode?> Run(string cmd, JsonObject? args = null, int timeoutMs = 8000)
    {
        if (!await WaitConnected(4500))
            throw new ToolError(Port == 0
                ? "All bridge ports 4774-4778 are busy (too many Spotify MCP servers running)."
                : "The in-app bridge isn't connected. Run Spotify Loops (it installs the bridge into Spotify and keeps it there after updates), then open Spotify.");
        var sock = ws!;
        var id = Interlocked.Increment(ref nextId);
        var tcs = new TaskCompletionSource<JsonNode?>(TaskCreationOptions.RunContinuationsAsynchronously);
        pending[id] = tcs;
        try
        {
            var bytes = Encoding.UTF8.GetBytes(new JsonObject { ["id"] = id, ["cmd"] = cmd, ["args"] = args?.DeepClone() ?? new JsonObject() }.ToJsonString());
            await sendLock.WaitAsync();
            try { await sock.SendAsync(bytes, WebSocketMessageType.Text, true, CancellationToken.None); }
            finally { sendLock.Release(); }
            return await tcs.Task.WaitAsync(TimeSpan.FromMilliseconds(timeoutMs));
        }
        catch (TimeoutException) { throw new ToolError($"Spotify didn't answer `{cmd}` in time."); }
        finally { pending.TryRemove(id, out _); }
    }
}

// ───────────────────────────── fallback: Windows media session ─────────────────────────────
static class Local
{
    static GlobalSystemMediaTransportControlsSessionManager? mgr;
    static readonly string Exe = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "Spotify", "Spotify.exe");

    public static bool Running => Process.GetProcessesByName("Spotify").Length > 0;

    static async Task<GlobalSystemMediaTransportControlsSession?> Session()
    {
        mgr ??= await GlobalSystemMediaTransportControlsSessionManager.RequestAsync();
        return mgr.GetSessions().FirstOrDefault(s => s.SourceAppUserModelId.Contains("Spotify", StringComparison.OrdinalIgnoreCase));
    }

    /// Start Spotify in the tray (no window) if it isn't running. Returns true if it had to start it.
    public static bool EnsureRunning()
    {
        if (Running) return false;
        if (!File.Exists(Exe)) throw new ToolError($"Spotify not found at {Exe}");
        Process.Start(new ProcessStartInfo(Exe, "--autostart --minimized") { UseShellExecute = true, WindowStyle = ProcessWindowStyle.Minimized });
        return true;
    }

    static string Fmt(TimeSpan t) => $"{(int)t.TotalMinutes}:{t.Seconds:00}";

    static async Task<JsonObject> State(GlobalSystemMediaTransportControlsSession s)
    {
        var p = await s.TryGetMediaPropertiesAsync();
        var i = s.GetPlaybackInfo();
        var t = s.GetTimelineProperties();
        var pos = t.Position;
        bool playing = i.PlaybackStatus == GlobalSystemMediaTransportControlsSessionPlaybackStatus.Playing;
        if (playing && t.LastUpdatedTime > DateTimeOffset.MinValue) pos += DateTimeOffset.Now - t.LastUpdatedTime;
        if (t.EndTime > TimeSpan.Zero && pos > t.EndTime) pos = t.EndTime;
        return new JsonObject
        {
            ["title"] = p.Title, ["artist"] = p.Artist, ["album"] = p.AlbumTitle, ["playing"] = playing,
            ["position"] = Fmt(pos), ["duration"] = Fmt(t.EndTime),
            ["shuffle"] = i.IsShuffleActive, ["via"] = "media-session fallback",
        };
    }

    public static async Task<JsonObject> Do(string cmd, double num = 0)
    {
        var s = await Session() ?? throw new ToolError(Running ? "Spotify is open but nothing is loaded." : "Spotify is not running.");
        var before = await State(s);
        bool ok = cmd switch
        {
            "state" => true,
            "play" => await s.TryPlayAsync(),
            "pause" => await s.TryPauseAsync(),
            "toggle" => await s.TryTogglePlayPauseAsync(),
            "next" => await s.TrySkipNextAsync(),
            "previous" => await s.TrySkipPreviousAsync(),
            "seek" => await s.TryChangePlaybackPositionAsync((long)(num * TimeSpan.TicksPerSecond)),
            _ => throw new ToolError($"`{cmd}` needs the in-app bridge."),
        };
        if (!ok) throw new ToolError($"Spotify refused `{cmd}`.");
        if (cmd == "state") return before;
        string key = cmd is "next" or "previous" ? "title" : cmd == "seek" ? "" : "playing";
        var sw = Stopwatch.StartNew();
        JsonObject after;
        do
        {
            await Task.Delay(40);
            after = await State(s);
            if (key == "" || !JsonNode.DeepEquals(before[key], after[key])) break;
        } while (sw.ElapsedMilliseconds < 1200);
        return after;
    }
}

// ───────────────────────────── tools ─────────────────────────────
record Tool(string Name, string Desc, JsonObject Schema, Func<JsonObject, Task<JsonNode?>> Run)
{
    public JsonObject Describe() => new() { ["name"] = Name, ["description"] = Desc, ["inputSchema"] = Schema.DeepClone() };
}

static class Tools
{
    static JsonObject Schema(params (string name, string type, string desc, string[]? options)[] props)
    {
        var p = new JsonObject();
        foreach (var (name, type, desc, options) in props)
        {
            var o = new JsonObject { ["type"] = type, ["description"] = desc };
            if (options is not null) o["enum"] = new JsonArray(options.Select(x => (JsonNode)x).ToArray());
            p[name] = o;
        }
        return new JsonObject { ["type"] = "object", ["properties"] = p };
    }
    static JsonObject Req(JsonObject schema, params string[] req) { schema["required"] = new JsonArray(req.Select(r => (JsonNode)r).ToArray()); return schema; }

    static readonly string[] Types = ["track", "album", "playlist", "artist", "episode", "show"];

    /// Run on the in-app bridge; for basic transport, fall back to the media session if the bridge is down.
    static Func<JsonObject, Task<JsonNode?>> Cmd(string cmd, bool fallback = false) => async a =>
    {
        if (fallback && !await Bridge.WaitConnected(Local.Running ? 1500 : 0) && Local.Running)
            return await Local.Do(cmd, a["seconds"] is JsonValue v && v.TryGetValue<double>(out var d) ? d : 0);
        return await Bridge.Run(cmd, a);
    };

    public static Dictionary<string, Tool> All() => new Tool[]
    {
        new("now_playing", "What's playing in Spotify: title, artist, album, uri, playing, position, volume, shuffle, repeat, liked.",
            Schema(), Cmd("state", fallback: true)),

        new("play", "Play in the Spotify app. No args = resume. `query` = search and play the top hit (e.g. \"EL TAWLIFA Mousv\"; set `type` " +
                    "for album/playlist/artist). `uri` = spotify: URI or open.spotify.com link. `liked: true` = Liked Songs.",
            Schema(("query", "string", "What to search for and play", null),
                   ("uri", "string", "spotify:track/album/playlist/artist URI or open.spotify.com link", null),
                   ("type", "string", "What `query` is (default track)", Types),
                   ("liked", "boolean", "Play your Liked Songs", null),
                   ("shuffle", "boolean", "Set shuffle before starting", null)),
            async a => a.Count == 0 ? await Cmd("play", fallback: true)(a) : await Bridge.Run("play", a)),

        new("pause", "Pause.", Schema(), Cmd("pause", fallback: true)),
        new("toggle", "Play/pause toggle.", Schema(), Cmd("toggle", fallback: true)),
        new("next", "Skip to the next track.", Schema(), Cmd("next", fallback: true)),
        new("previous", "Previous track (or restart the current one).", Schema(), Cmd("previous", fallback: true)),
        new("seek", "Jump to a position in the current track.", Req(Schema(("seconds", "number", "Position in seconds", null)), "seconds"), Cmd("seek", fallback: true)),
        new("volume", "Set Spotify's volume, 0-100.", Req(Schema(("percent", "number", "0-100", null)), "percent"), Cmd("volume")),
        new("shuffle", "Turn shuffle on/off.", Req(Schema(("on", "boolean", "true = on", null)), "on"), Cmd("shuffle")),
        new("repeat", "Set repeat mode.", Req(Schema(("mode", "string", "off, context (repeat playlist/album) or track (repeat one)", ["off", "context", "track"])), "mode"), Cmd("repeat")),

        new("search", "Search Spotify from inside the app. Returns name, by, album, uri — pass a uri to play/queue_add/open.",
            Req(Schema(("query", "string", "Search text", null), ("type", "string", "Default track", Types), ("limit", "number", "1-20, default 5", null)), "query"),
            Cmd("search")),
        new("queue_add", "Add to the queue by `query` (top track hit) or `uri`.",
            Schema(("query", "string", "Track to search for", null), ("uri", "string", "spotify: URI or link", null), ("type", "string", "Default track", Types)),
            Cmd("queue_add")),
        new("queue", "Show what's playing and the upcoming queue.", Schema(), Cmd("queue")),
        new("playlists", "List your playlists (and folders) with URIs.", Schema(), Cmd("playlists")),
        new("like", "Add a track to Liked Songs (default: the current track). `on: false` removes it.",
            Schema(("uri", "string", "Track URI (default current)", null), ("on", "boolean", "false = unlike", null)), Cmd("like")),
        new("open", "Open a page in the Spotify app window: an album/playlist/artist `uri`, or `search` text.",
            Schema(("uri", "string", "spotify: URI or link", null), ("search", "string", "Open the search page for this text", null)), Cmd("open")),

        new("launch", "Start Spotify in the background (tray, no window) and wait for the in-app bridge.", Schema(),
            async _ =>
            {
                var started = Local.EnsureRunning();
                var ok = await Bridge.WaitConnected(started ? 20000 : 4000);
                return new JsonObject { ["started"] = started, ["bridge_connected"] = ok, ["port"] = Bridge.Port };
            }),
    }.ToDictionary(t => t.Name);
}
