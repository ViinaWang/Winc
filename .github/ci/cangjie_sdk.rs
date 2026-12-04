//! Real SDK integration tests, run only by the fork's SDK validation workflow.
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_core::LineEnding;
use winc_editor::format::{Cancel, FormatRange, Formatter, Job, Plan};
use winc_editor::shell::Shell;
use winc_lsp::{Client, CompletionTrigger, DocumentChanges, Event, Request, Response};

const WAIT: Duration = Duration::from_secs(60);

const SOURCE: &str = "package demo\n\nfunc add(a: Int64, b: Int64): Int64 {\n    a + b\n}\n\nmain() {\n    let 文本 = \"😀\"; let result=add(1,2)\n    println(文本)\n    println(result)\n    println(twice(result))\n}\n";

fn project() -> PathBuf {
    PathBuf::from(std::env::var_os("CJ_SMOKE_PROJECT").unwrap())
}

/// Simulate a GUI launch without the SDK environment exported by setup-cangjie.
fn sdk_shell() -> Shell {
    let sdk = PathBuf::from(std::env::var_os("CANGJIE_HOME").unwrap());
    let mut vars = vec![("PATH".into(), "/usr/bin:/bin".into())];
    if let Some(home) = std::env::var_os("HOME") {
        vars.push(("HOME".into(), home));
    }
    let base = Shell::with_vars(vars);
    assert!(base.find("LSPServer").is_none());
    assert!(base.find("cjfmt").is_none());
    let loaded = base.with_cangjie_sdk(&sdk).unwrap();
    assert!(loaded.find("LSPServer").is_some());
    assert!(loaded.find("cjfmt").is_some());
    assert!(base.find("LSPServer").is_none());
    assert!(base.find("cjfmt").is_none());
    loaded
}

fn apply(text: &Rope, changes: &[winc_core::Change]) -> String {
    let mut text = text.clone();
    for change in changes {
        text.remove(change.start..change.start + change.removed.chars().count());
        text.insert(change.start, &change.inserted);
    }
    text.to_string()
}

fn format(formatter: &Formatter, file: &Path, input: &str, range: Option<usize>) -> String {
    let text = Rope::from_str(input);
    let mut plan = Plan::new(winc_syntax::find("cangjie").unwrap(), file, None, None).unwrap();
    if let Some(line) = range {
        plan.restrict(&FormatRange::new(&text, text.line_to_char(line), text.line_to_char(line + 1))).unwrap();
    }
    let job = Job {
        plan,
        line_ending: LineEnding::detect(&text),
        text: text.clone(),
        timeout: WAIT,
    };
    let result = formatter.run(job, &Cancel::default()).unwrap();
    assert_eq!(result.tool, "cjfmt");
    apply(&text, &result.changes)
}

#[test]
fn real_cjfmt_formats_unsaved_contents_and_ranges() {
    let root = project();
    let file = root.join("src/format-smoke.cj");
    let saved = "package demo\n";
    std::fs::write(&file, saved).unwrap();
    let shell = sdk_shell();
    let command = shell.command(Path::new("cjfmt"));
    let formatter = Formatter::with_vars(
        command.get_envs().filter_map(|(key, value)| {
            value.map(|value| (key.to_os_string(), value.to_os_string()))
        }).collect(),
    );
    let input = "package demo\n\nfunc one(): Int64 {1+2}\n\nfunc two(): Int64 {3+4}\n";
    let all = format(&formatter, &file, input, None);
    assert!(all.contains("1 + 2") && all.contains("3 + 4"), "{all}");
    assert_eq!(format(&formatter, &file, &all, None), all);
    let ranged = format(&formatter, &file, input, Some(2));
    assert!(ranged.contains("1 + 2") && ranged.contains("3+4"), "{ranged}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);
    assert!(!std::fs::read_dir(file.parent().unwrap()).unwrap().any(|entry| {
        entry.unwrap().file_name().to_string_lossy().starts_with(".winc-format-")
    }));
    std::fs::remove_file(file).unwrap();
}

/// Wait for an event of interest, without assuming which progress messages the server sends.
fn wait_for<T>(client: &Client, wakes: &Receiver<()>, mut select: impl FnMut(Event) -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        for event in client.drain() {
            eprintln!("{event:?}");
            if let Event::Stopped { error } = &event {
                panic!("language server stopped: {error:?}\n{}", client.stderr());
            }
            if let Some(result) = select(event) {
                return result;
            }
        }
        wakes.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap_or_else(|error| {
            panic!("language server event timeout: {error}\n{}", client.stderr());
        });
    }
}

fn request(client: &mut Client, wakes: &Receiver<()>, uri: &str, request: Request) -> Response {
    let id = client.request(uri.to_owned(), 1, request, WAIT).unwrap();
    wait_for(client, wakes, |event| match event {
        Event::Response { id: received, result, .. } if received == id => Some(result.unwrap_or_else(|error| panic!("{error:?}\n{}", client.stderr()))),
        _ => None,
    })
}

#[test]
fn real_lspserver_handles_winc_client_requests() {
    let root = project();
    let file = root.join("src/main.cj");
    std::fs::write(&file, SOURCE).unwrap();
    let helper = root.join("src/helpers.cj");
    std::fs::write(&helper, "package demo\n\nfunc twice(n: Int64): Int64 {\n    n * 2\n}\n").unwrap();
    let helper_uri = winc_lsp::file_uri(&helper).unwrap();
    let build = std::process::Command::new("cjpm")
        .arg("build")
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(build.status.success(), "{}\n{}", String::from_utf8_lossy(&build.stdout), String::from_utf8_lossy(&build.stderr));
    assert_eq!(winc_syntax::detect("main.cj").id, "cangjie");
    assert_eq!(winc_lsp::root_for(&file, "cangjie", Some(&root), &[]), Some(root.clone()));
    let shell = sdk_shell();
    let checked = shell.check_lsp("cangjie", None);
    assert_eq!(checked.server.unwrap().name, "LSPServer");
    let command = shell.lsp_command("cangjie", &root, None).unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut client = Client::start(root, winc_lsp::ServerProfile::Cangjie, move || Ok(command), move || { let _ = wake.send(()); }).unwrap();
    let caps = wait_for(&client, &wakes, |event| match event {
        Event::Ready(caps) => Some(caps),
        _ => None,
    });
    assert!(caps.hover && caps.definition && caps.completion.is_some(), "{caps:?}");
    let uri = winc_lsp::file_uri(&file).unwrap();
    let text = Rope::from_str(SOURCE);
    let language = winc_lsp::language_id("cangjie", &file);
    assert_eq!(language, "Cangjie");
    client.did_open(uri.clone(), language.to_owned(), 1, text.clone());
    let diagnostics = wait_for(&client, &wakes, |event| match event {
        Event::Diagnostics(diagnostics) if diagnostics.uri == uri => Some(diagnostics),
        _ => None,
    });
    assert!(diagnostics.items.is_empty(), "{diagnostics:?}");
    let at = SOURCE[..SOURCE.rfind("add(1,2)").unwrap()].chars().count();
    let position = caps.encoding.position(&text, at + 1).unwrap();
    let result = request(&mut client, &wakes, &uri, Request::Definition(position));
    assert!(matches!(result, Response::Definition(ref locations) if locations.iter().any(|location| location.uri == uri && location.selection.start.line == 2)), "{result:?}");
    let result = request(&mut client, &wakes, &uri, Request::Hover(position));
    assert!(matches!(result, Response::Hover(Some(ref hover)) if hover.contents.iter().any(|item| item.value.contains("add"))), "{result:?}");
    let completion = caps.encoding.position(&text, at + 2).unwrap();
    let result = request(&mut client, &wakes, &uri, Request::Completion { position: completion, trigger: CompletionTrigger::Invoked });
    assert!(matches!(result, Response::Completion(Some(ref completion)) if completion.items.iter().any(|item| item.label.contains("add"))), "{result:?}");
    let cross = SOURCE[..SOURCE.rfind("twice(result)").unwrap()].chars().count();
    let cross_position = caps.encoding.position(&text, cross + 1).unwrap();
    let result = request(&mut client, &wakes, &uri, Request::Definition(cross_position));
    assert!(matches!(result, Response::Definition(ref locations) if locations.iter().any(|location| location.uri == helper_uri && location.selection.start.line == 2)), "{result:?}");
    let start = caps.encoding.position(&text, at).unwrap();
    let end = caps.encoding.position(&text, at + 3).unwrap();
    client.did_change(uri.clone(), 2, DocumentChanges::Incremental(vec![winc_lsp::Change {
        range: winc_lsp::Range { start, end },
        text: "missingFunction".to_owned(),
    }]));
    // As in the editor, request semantic tokens after each edit to refresh analysis.
    check_analysis(&mut client, &wakes, &uri, 2, Some("missingFunction"));
    let changed = Rope::from_str(&SOURCE.replace("add(1,2)", "missingFunction(1,2)"));
    let repaired_end = caps.encoding.position(&changed, at + "missingFunction".len()).unwrap();
    client.did_change(uri.clone(), 3, DocumentChanges::Incremental(vec![winc_lsp::Change {
        range: winc_lsp::Range { start, end: repaired_end },
        text: "add".to_owned(),
    }]));
    check_analysis(&mut client, &wakes, &uri, 3, None);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), SOURCE);
    client.did_close(uri);
    client.shutdown();
}

fn check_analysis(client: &mut Client, wakes: &Receiver<()>, uri: &str, revision: u64, error: Option<&str>) {
    let semantic_id = client.request(
        uri.to_owned(),
        revision,
        Request::Interactive(winc_lsp::InteractiveRequest::SemanticFull(None)),
        WAIT,
    ).unwrap();
    let mut diagnosed = false;
    let mut highlighted = false;
    wait_for(client, wakes, |event| {
        match event {
            Event::Diagnostics(diagnostics) if diagnostics.uri == uri => {
                diagnosed = match error {
                    Some(message) => diagnostics.items.iter().any(|item| item.message.contains(message)),
                    None => diagnostics.items.is_empty(),
                };
            }
            Event::Response { id, result, .. } if id == semantic_id => {
                let response = result.unwrap_or_else(|error| panic!("{error:?}\n{}", client.stderr()));
                assert!(matches!(response,
                    Response::Interactive(winc_lsp::InteractiveResponse::SemanticFull(
                        winc_lsp::SemanticTokens::Full { ref data, .. }
                    )) if !data.is_empty()
                ), "{response:?}");
                highlighted = true;
            }
            _ => {}
        }
        (diagnosed && highlighted).then_some(())
    });
}
