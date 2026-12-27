//! Each way an extension asks for its moments, each thing that only looks
//! like one, and what is said when it can't be told.

use std::cell::Cell;
use std::path::Path;

use super::follow::{MOST_BYTES, MOST_FILES};
use super::*;

/// The events of an extension of one file whose moments are all known.
#[track_caller]
fn events(text: &str) -> Vec<String> {
    let found = hooks(text);
    assert_eq!(found.unread, [], "{:?}", found.events);
    found.events
}

/// The body of an extension whose object is `pi`.
fn with_pi(body: &str) -> String {
    format!("export default function (pi: ExtensionAPI) {{\n{body}\n}}\n")
}

/// The extension that starts at the first of `files`, in the folder `/x`.
fn of_files(files: &[(&str, &str)]) -> Hooks {
    let mut reader = Reader::new(Path::new("/x"), |path| {
        let mut files = files.iter();
        let found = files.find(|(name, _)| Path::new("/x").join(name) == path);
        found.map_or(Code::None, |(_, text)| Code::Is(text.to_string()))
    });
    reader.extension(&Path::new("/x").join(files[0].0))
}

fn only(events: &[&str]) -> Hooks {
    Hooks {
        events: events.iter().map(|event| event.to_string()).collect(),
        unread: Vec::new(),
    }
}

fn unread(events: &[&str], why: Unread) -> Hooks {
    Hooks {
        unread: vec![why],
        ..only(events)
    }
}

#[test]
fn the_events_come_once_each_in_the_order_they_happen() {
    let text = with_pi(
        r#"pi.on("session_shutdown", stop);
        pi.on("tool_call", (event) => check(event));
        pi.on('input', async (event, ctx) => { return undefined; });
        if (enabled) pi.on(`session_start`, start);
        pi.on("tool_call", (event) => log(event));"#,
    );
    let expected = ["session_start", "input", "tool_call", "session_shutdown"];
    assert_eq!(events(&text), expected);
}

#[test]
fn an_event_nobody_knows_goes_by_its_own_name_after_the_rest() {
    let text = with_pi(r#"pi.on("dream_start", f); pi.on("agent_end", f); pi.on("a_new_one", f);"#);
    assert_eq!(events(&text), ["agent_end", "a_new_one", "dream_start"]);
    let mut known = EVENTS.to_vec();
    known.sort_unstable();
    known.dedup();
    assert_eq!(known.len(), EVENTS.len());
}

/// As the real packages write the function Pi calls.
#[test]
fn pi_calls_what_the_file_gives_by_default() {
    for text in [
        // gentle-fast, pi-btw.
        r#"export default function (pi: ExtensionAPI) { pi.on("input", f); }"#,
        // gentle-engram, with another name for it.
        r#"export default function register(api: ExtensionAPI): void { api.on("input", f); }"#,
        "export default async function run(\n\tpi: unknown,\n\tdeps?: Deps,\n): Promise<void> {\n\tconst api = pi as ExtensionAPI;\n\tapi.on(\"input\", f);\n}",
        // gentle-ui.ts.
        r#"export default (pi: ExtensionAPI): void => { pi.on("input", f); };"#,
        r#"export default pi => pi.on("input", f)"#,
        // gentle-program-identity.
        r#"export function create(env = process.env) { return (pi: ExtensionAPI): void => { if (env.X) return; pi.on("input", f); }; }
           export default create();"#,
        // child-context.
        r#"export function create(env: Env = process.env): (pi: ExtensionAPI) => void {
               return (pi) => { pi.on("input", f); };
           }
           export default function childContext(pi: ExtensionAPI): void { create()(pi); }"#,
        // gentle-ai.
        r#"function create(deps: Deps = {}) { const x = 1; return function gentleAi(pi: ExtensionAPI): void { pi.on("input", f); }; }
           export default function (pi: ExtensionAPI): void { return create()(pi); }"#,
        // The bundle of pi-web-access.
        "function index_default(pi) {\n  pi.on(\"input\", f);\n}\nexport {\n  index_default as default,\n  other\n};",
        r#"const extension: ExtensionFactory = async (pi) => { pi.on("input", f); };
           export default extension;"#,
        r#"module.exports = function (pi) { pi.on("input", f); };"#,
        r#""use strict"; Object.defineProperty(exports, "__esModule", { value: true });
           exports.default = main; function main(pi) { pi.on("input", f); }"#,
    ] {
        assert_eq!(events(text), ["input"], "{text}");
    }
    assert_eq!(events("export default function () { start(); }"), [""; 0]);
}

#[test]
fn it_is_followed_by_any_name_in_its_file() {
    for body in [
        r#"const api = pi as ExtensionAPI; api.on("input", f);"#,
        r#"(pi as unknown as Api).on("input", f);"#,
        r#"pi?.on?.("input", f);"#,
        r#"pi["on"]("input", f);"#,
        r#"pi.on<"input">("input", f);"#,
        r#"const { on } = pi; on("input", f);"#,
        r#"const { on: listen, registerTool } = pi; listen("input", f);"#,
        r#"const on = pi.on.bind(pi); on("input", f);"#,
        r#"pi.on.call(pi, "input", f);"#,
        // gentle-notifications.
        r#"const remember = (off) => offs.push(off); remember(pi.on("input", (event, ctx) => { go(); }));"#,
        r#"const off = pi.on("input", () => { off(); });"#,
        r#"let api; api = pi; later(() => api.on("input", f));"#,
        r#"const it = given ?? pi; it.on("input", f);"#,
        r#"const it = new Proxy(pi, { get: (target, key) => Reflect.get(target, key) }); it.on("input", f);"#,
        r#"const deps = { pi, ctx: 1 }; deps.pi.on("input", f);"#,
        r#"const deps = { host: { api: pi } }; const { host: { api } } = deps; api.on("input", f);"#,
    ] {
        assert_eq!(events(&with_pi(body)), ["input"], "{body}");
    }
}

#[test]
fn it_is_followed_into_functions_and_classes_of_its_file() {
    for (body, rest) in [
        (
            "register(1, pi);",
            r#"function register(n: number, host: ExtensionAPI) { host.on("input", f); }"#,
        ),
        (
            "register(pi);",
            r#"const register = (host) => { inner(host); }; const inner = host => host.on("input", f);"#,
        ),
        // `installBackgroundCacheWarming` of gentle-pi.
        (
            "install(pi as unknown as Parameters<typeof install>[0], () => ({ a: 1 }));",
            r#"function install(pi: Events, state: () => State): void { pi.on("input", (event) => { const { a } = state(); }); }"#,
        ),
        (
            "register({ pi, ctx });",
            r#"function register({ pi: host, ctx }: Deps) { host.on("input", f); }"#,
        ),
        (
            "register({ pi, ctx });",
            r#"function register(deps: Deps) { deps.pi.on("input", f); }"#,
        ),
        (
            "new Bridge(pi, 3).start();",
            r#"class Bridge { constructor(private readonly host: ExtensionAPI, n: number) {} start() { this.host.on("input", f); } }"#,
        ),
        (
            "const one = new Bridge(pi);",
            r#"class Base { host: ExtensionAPI; constructor(host: ExtensionAPI) { this.host = host; } }
               class Bridge extends Base { go() { this.host.on("input", f); } }
               class Other { host: Emitter = new Emitter(); go() { this.host.on("data", f); } }
               function unused() { new Base(1).host.on("nothing", f); }"#,
        ),
        (
            "new Bridge(1, pi);",
            r#"class Base { constructor(protected host: ExtensionAPI) {} }
               class Bridge extends Base { constructor(n: number, pi: ExtensionAPI) { super(pi); } go() { this.host.on("input", f); } }"#,
        ),
        (
            "for (const add of [one, two]) add(pi);",
            r#"function one(pi) { pi.on("input", f); } const two = (pi) => {};"#,
        ),
        (
            "parts.one(pi);",
            r#"const parts = { one(pi: ExtensionAPI) { pi.on("input", f); }, two: 2 };"#,
        ),
    ] {
        let text = format!("{}{rest}", with_pi(body));
        assert_eq!(hooks(&text).events, ["input"], "{text}");
    }
}

#[test]
fn a_name_of_its_own_inside_is_another() {
    let text = with_pi(
        r#"pi.on("input", (event) => { const pi = new Emitter(); pi.on("data", f); });
        sockets.forEach((pi) => { pi.on("close", f); });
        function other(pi: Socket) { pi.on("error", f); }
        try { x(); } catch (pi) { pi.on("end", f); }"#,
    );
    assert_eq!(events(&text), ["input"]);
}

#[test]
fn what_only_looks_like_one_isnt() {
    let text = with_pi(
        r#"process.on("SIGINT", stop);
        child.stdout?.on("data", (chunk) => { out += chunk; });
        socket.on("error", () => finish(false));
        pi.events.on("herdr:blocked", (data) => {});
        if (typeof pi.events?.on === "function") pi.events.on(CHANNEL, f);
        pi.events?.on?.(CHANNEL, f);
        const [shell, api] = await Promise.all([read(), write()]);
        const DISPLAY = { on: "yolo", off: "none" }; show(DISPLAY.on);
        win.on("closed", () => {});
        const tools = getActiveTools.call(pi); seen.has(pi); console.log(pi);
        if (!pi?.on || typeof pi.on !== "function") return;
        pi.registerTool({ name: "x", on: true }); pi.off?.("input", f);
        const re = /pi.on("tool_call", f)/g; const half = total / 2 / pi.width;"#,
    );
    assert_eq!(events(&text), [""; 0]);
}

#[test]
fn comments_and_strings_arent_code() {
    let text = with_pi(
        r#"// pi.on("agent_end", f);
        /* pi.on("agent_start", f);
           it's pi.on("turn_end", f) */
        const help = 'pi.on("context", f)'; const more = "it's /* fine";
        const doc = `pi.on("tool_call", f) ${name(`pi.on("tool_result", f)`)} // {`;
        const url = "https://example.com"; pi.on("input", f); // pi.on("user_bash", f)
        const quote = /["'`/*]/.test(url) ? '\'' : "\"pi.on(";
        "#,
    );
    assert_eq!(events(&text), ["input"]);
    // What is worked out in a string is.
    let text = with_pi(r#"log(`${pi.on("input", f)} done`);"#);
    assert_eq!(events(&text), ["input"]);
}

#[test]
fn a_type_isnt_code() {
    let text = r#"
        interface Host { on(event: "error", listener: (error: Error) => void): unknown; pi?: Pi }
        declare function open(pi: Api): void;
        type Make = (pi: ExtensionAPI) => { on: string };
        export default function <T extends Map<string, T>>(pi: ExtensionAPI, deps: Deps<T> = {}): asserts pi is Host {
            const table: Map<string, Array<() => void>> = new Map<string, Array<() => void>>();
            const keep = <K,>(x: K): x is K => true;
            pi.on("input", ((event: unknown): undefined | { a: 1 } => { return; }) as never);
        }"#;
    assert_eq!(events(text), ["input"]);
}

#[test]
fn an_event_by_another_name_is_read_where_it_is_written() {
    for (body, expected) in [
        (r#"const NAME = "input"; pi.on(NAME, f);"#, vec!["input"]),
        // gentle-tower.
        (
            r#"for (const name of ["turn_end", "agent_end", "model_select"] as const) {
                pi.on(name as "turn_end", (_event, c) => { ctx = c; });
            }"#,
            vec!["turn_end", "agent_end", "model_select"],
        ),
        (
            r#"const NAMES: readonly string[] = Object.freeze(["input", "context"]);
            for (const name of [...NAMES, "agent_end"]) pi.on(name, f);"#,
            vec!["input", "context", "agent_end"],
        ),
        (
            r#"const EVENTS = { start: "session_start", "end": "agent_end" } as const; pi.on(EVENTS.start, f);"#,
            vec!["session_start"],
        ),
        (
            r#"pi.on(late ? "agent_settled" : "agent_end", f);"#,
            vec!["agent_end", "agent_settled"],
        ),
    ] {
        assert_eq!(events(&with_pi(body)), expected, "{body}");
    }
}

/// Never left out: what is known is told, and that there may be more.
#[test]
fn what_cant_be_told_is_said() {
    for body in [
        r#"pi.on(name(), f);"#,
        r#"let name = "input"; name = other; pi.on(name, f);"#,
        r#"pi.on("tool_" + kind, f);"#,
        r#"pi.on(`tool_${kind}`, f);"#,
        // pi-pretty of gentle-pi.
        r#"const more = new Proxy(pi, { get: () => (event, handler) => { pi.on(event, handler); } });"#,
        r#"pi[method]("input", f);"#,
        r#"pi.on.apply(pi, args);"#,
        r#"handlers.forEach((handler) => handler(pi));"#,
        r#"const all = [pi];"#,
        r#"globalThis.api = pi;"#,
        r#"return pi;"#,
        r#"run(...[1], ...[pi]);"#,
        r#"function many(...all) {} many(pi);"#,
    ] {
        let text = with_pi(&format!("pi.on(\"agent_end\", f);\n{body}"));
        assert_eq!(
            hooks(&text),
            unread(&["agent_end"], Unread::Written),
            "{body}"
        );
    }
    assert_eq!(hooks("export const x = 1;"), unread(&[], Unread::Written));
    let broken = "export default function (pi) { pi.on('input', f);";
    assert_eq!(hooks(broken), unread(&[], Unread::Unreadable));
}

#[test]
fn it_is_followed_into_the_files_of_its_folder() {
    let found = of_files(&[
        (
            "extensions/index.ts",
            r#"import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
            import voice, { type Deps, install as start } from "../lib/voice.ts";
            import * as more from "./more.js";
            import { passed, EVENT } from "./index-of";
            export default function (pi: ExtensionAPI) {
                voice(pi); start(pi, {}); more.later(pi); passed(pi); pi.on(EVENT, f);
            }"#,
        ),
        (
            "lib/voice.ts",
            r#"export default (pi) => { pi.on("input", f); };
            export async function install(host: ExtensionAPI, deps: Deps) {
                const { late } = await import("./late");
                late(host);
            }
            export function unused(pi) { pi.on("user_bash", f); }"#,
        ),
        (
            "extensions/more.ts",
            r#"export const later = (pi) => pi.on("agent_end", f);"#,
        ),
        (
            "extensions/index-of/index.ts",
            r#"export { own as passed } from "./own.mjs"; export * from "./names";"#,
        ),
        (
            "extensions/index-of/own.mjs",
            r#"function own(pi) { pi.on("context", f); } export { own };"#,
        ),
        (
            "extensions/index-of/names.ts",
            r#"export const EVENT = "session_tree";"#,
        ),
        (
            "lib/late/index.js",
            r#"exports.late = function (pi) { pi.on("session_shutdown", f); };"#,
        ),
    ]);
    let expected = [
        "input",
        "context",
        "agent_end",
        "session_tree",
        "session_shutdown",
    ];
    assert_eq!(found, only(&expected));
}

#[test]
fn code_of_others_isnt_looked_into_and_that_is_said() {
    let entry = |import: &str| {
        format!(
            "import {{ add }} from \"{import}\";\n{}",
            with_pi("pi.on(\"input\", f); add(pi);")
        )
    };
    let theirs = r#"export function add(pi) { pi.on("tool_call", f); }"#;
    for (import, why) in [
        ("some-package", Unread::Elsewhere),
        ("node:fs", Unread::Elsewhere),
        ("../../outside.ts", Unread::Elsewhere),
        ("../node_modules/kit/index.js", Unread::Elsewhere),
        ("./gone", Unread::Unreadable),
    ] {
        let entry = entry(import);
        let found = of_files(&[
            ("src/index.ts", &entry),
            ("node_modules/kit/index.js", theirs),
            ("../outside.ts", theirs),
        ]);
        assert_eq!(found, unread(&["input"], why), "{import}");
    }
    // One that is given nothing of Pi's has nothing to say.
    let text = format!("import {{ add }} from \"kit\"; add(1);{}", with_pi(""));
    assert_eq!(hooks(&text), only(&[]));
}

#[test]
fn a_minified_file_isnt_read_and_a_long_text_in_one_is() {
    let line = r#"function t(e){e.on("input",n)}"#.repeat(200);
    let text = format!("{line}export default t;");
    assert_eq!(hooks(&text), unread(&[], Unread::Minified));
    let picture = "A".repeat(50_000);
    let text = format!(
        "const LOGO = \"{picture}\";{}",
        with_pi(r#"pi.on("input", f);"#)
    );
    assert_eq!(hooks(&text), only(&["input"]));
}

#[test]
fn no_more_is_read_than_the_limits() {
    let text = "import { a } from \"./big\"; import { b } from \"./shut\";".to_string()
        + &with_pi("pi.on(\"input\", f); a(pi); b(pi);");
    let mut reader = Reader::new(Path::new("/x"), |path| match path.to_str() {
        Some("/x/index.ts") => Code::Is(text.clone()),
        Some("/x/big.ts") => Code::TooLarge,
        Some("/x/shut.ts") => Code::Unreadable,
        _ => Code::None,
    });
    let found = reader.extension(Path::new("/x/index.ts"));
    let why = vec![Unread::TooLarge, Unread::Unreadable];
    assert_eq!((found.events, found.unread), (vec!["input".into()], why));

    // A chain of files that never ends, small or big.
    for (padding, most) in [(0, MOST_FILES), (MOST_BYTES / 4, 5)] {
        let reads = Cell::new(0);
        let mut reader = Reader::new(Path::new("/x"), |path| {
            let name = path.file_stem().unwrap().to_str().unwrap();
            let kind = path.extension().and_then(|kind| kind.to_str());
            let (Ok(n), Some("ts")) = (name.parse::<usize>(), kind) else {
                return Code::None;
            };
            reads.set(reads.get() + 1);
            Code::Is(format!(
                "import {{ go as next }} from \"./{}\";
                export function go(pi) {{ next(pi); }}
                export default go;\n// {}",
                n + 1,
                " ".repeat(padding),
            ))
        });
        let found = reader.extension(Path::new("/x/0.ts"));
        assert_eq!(found, unread(&[], Unread::TooLarge));
        assert!(reads.get() <= most + 1, "{} of {most}", reads.get());
    }
}

/// Kept in a name that other files have too, who knows what they do with it.
#[test]
fn what_other_files_may_take_isnt_known() {
    for (body, rest) in [
        ("api = pi;", "export let api;"),
        (
            "state.pi = pi;",
            "const state = {}; export { state as shared };",
        ),
        ("state.pi = pi;", "import { state } from \"./state\";"),
    ] {
        let text = format!("{}{rest}", with_pi(&format!("pi.on(\"input\", f); {body}")));
        let found = of_files(&[
            ("index.ts", &text),
            ("state.ts", "export const state = {};"),
        ]);
        assert_eq!(found, unread(&["input"], Unread::Written), "{text}");
    }
}

/// Code that goes round in circles ends too.
#[test]
fn what_goes_round_is_followed_once() {
    for (body, rest) in [
        (
            "one(pi);",
            "function one(pi) { two(pi); } function two(pi) { one(pi); pi.on(\"input\", f); }",
        ),
        (
            "new Own(pi);",
            "class Own { constructor(pi) { this.pi = pi; this.own = this; this.pi.on(\"input\", f); } }",
        ),
        (
            "const deps = { pi }; deps.deps = deps; deps.pi.on(\"input\", f);",
            "",
        ),
        (
            "pi.on(\"input\", f); more()(pi);",
            "function more() { if (a) return more(); return b ? more() : more() ?? more(); }",
        ),
    ] {
        let text = format!("{}{rest}", with_pi(body));
        assert_eq!(hooks(&text).events, ["input"], "{text}");
    }
}

/// Whatever a file holds, reading it never fails: at worst it isn't known.
#[test]
fn code_cut_anywhere_is_still_read() {
    let text = r#"import a, { b as c } from "./x"; export * from "./y"; export { a as d };
class A extends B<C> { #p = 1; constructor(private pi: P, ...r) { super(pi); this.q = pi; } m<T>(x: T): x is T { return !x; } }
const { e: [g], ...h } = await import("./z"), k = <T,>(x: T) => x.call(pi, `t${a ? `u${b}` : c}`), l = { pi, on() {}, "v": 1 };
for (const n of [...o, "p"] as const) pi?.on?.(n, /[/]"/g); if (q) (0, pi.on)("s", f); new Proxy(pi, {}).on.bind(pi);
export default async (pi = z) => { try { l.pi["on"](E.f, w); } catch { let x: Y<Z> = pi!; x = pi as V | W; } f<T>(pi); };"#;
    let cuts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    for at in cuts {
        for cut in [&text[..at], &text[at..]] {
            hooks(cut);
        }
        // Without one sign, and without three.
        for more in [1, 3] {
            let rest = text.get(at + more..).unwrap_or_default();
            hooks(&format!("{}{rest}", &text[..at]));
        }
    }
}

/// The files that several extensions share are read once.
#[test]
fn each_file_is_read_once() {
    let reads = Cell::new(0);
    let mut reader = Reader::new(Path::new("/x"), |path| match path.to_str() {
        Some("/x/a.ts" | "/x/b.ts") => Code::Is(
            r#"import { add } from "./lib"; export default function (pi) { add(pi); }"#.into(),
        ),
        Some("/x/lib.ts") => {
            reads.set(reads.get() + 1);
            Code::Is(r#"export const add = (pi) => pi.on("input", f);"#.into())
        }
        _ => Code::None,
    });
    for entry in ["/x/a.ts", "/x/b.ts"] {
        assert_eq!(reader.extension(Path::new(entry)), only(&["input"]));
    }
    drop(reader);
    assert_eq!(reads.get(), 1);
}
