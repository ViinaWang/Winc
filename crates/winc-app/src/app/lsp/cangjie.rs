//! 官方仓颉语言服务器的项目初始化。
//!
//! SDK 1.0.6 在客户端声明支持诊断版本号时可能访问未初始化的版本（ArkLanguageServer 的
//! ReadyForDiagnostics），因此只对该服务器关闭这一能力。普通 cjpm 单模块项目的初始化选项
//! 按项目清单与 SDK 位置构造，路径使用服务器所在主机的写法。

use std::path::{Path, PathBuf};

use toml_edit::DocumentMut;
use winc_config::Json;
use winc_editor::shell::{LspPlace, Shell, lsp_local_path, lsp_native_path, lsp_uri};
use winc_i18n::t;

use super::{ROOT_FS, ServerKey};

/// 清单通常只有几 KiB，限制读取同名大文件的开销。
const MANIFEST_LIMIT: u64 = 1 << 20;

/// 官方服务器的可执行文件名；自定义的其他服务器仍使用标准 LSP。
pub(super) fn is_server(program: &Path) -> bool {
    super::configured::server_name(program).eq_ignore_ascii_case("LSPServer")
}

/// 未配置命令时使用官方服务器；自定义命令仍按程序名区分。
pub(super) fn uses_sdk(command: Option<&str>) -> bool {
    command.is_none_or(|command| {
        winc_editor::shell::lsp_command_program(command)
            .is_some_and(|program| is_server(Path::new(&program)))
    })
}

/// 按 cjpm 清单初始化服务器。会访问文件系统，应在后台线程调用。
pub(super) fn configure(shell: &Shell, mut key: ServerKey) -> Result<ServerKey, String> {
    key.unversioned_diagnostics = true;
    let manifest = key.root.join("cjpm.toml");
    if (ROOT_FS.exists)(&manifest) {
        let source = (ROOT_FS.read)(&manifest, MANIFEST_LIMIT)
            .ok_or_else(|| t!("lsp-cangjie-manifest-unreadable").to_owned())?;
        let home = sdk_home(shell, &key);
        key.options = options(&key.root, &source, home.as_deref())?;
    }
    Ok(key)
}

/// 优先使用 `Shell` 环境中的 `CANGJIE_HOME`；否则按官方 SDK 的 `tools/bin` 布局查找。
fn sdk_home(shell: &Shell, key: &ServerKey) -> Option<PathBuf> {
    let (root, program) = (&key.root, &key.program);
    if LspPlace::of(root) == LspPlace::Local {
        let mut command = shell.command(program);
        command.envs(key.env.iter().map(|(name, value)| (name, value)));
        let home = command.get_envs().find_map(|(key, value)| {
            let matches = if cfg!(windows) {
                key.eq_ignore_ascii_case("CANGJIE_HOME")
            } else {
                key == "CANGJIE_HOME"
            };
            matches.then_some(value).flatten().map(PathBuf::from)
        });
        if let Some(home) = home.filter(|home| home.is_absolute()) {
            return Some(home);
        }
    }
    let program = lsp_local_path(root, program);
    let real = winc_config::files::canonicalize(&program).unwrap_or(program);
    let bin = real.parent()?;
    if !bin.ends_with("tools/bin") {
        return None;
    }
    bin.parent()?.parent().map(Path::to_path_buf)
}

fn uri(path: &Path) -> Result<String, String> {
    lsp_uri(path).ok_or_else(|| t!("lsp-unavailable").to_owned())
}

/// 清单中的目录相对于项目根目录；绝对路径使用项目所在主机的路径。
fn project_path(root: &Path, dir: &str) -> PathBuf {
    let path = Path::new(dir);
    if dir.starts_with('/') && LspPlace::of(root) != LspPlace::Local {
        lsp_local_path(root, path)
    } else if LspPlace::of(root) == LspPlace::Local {
        root.join(path)
    } else {
        winc_backend::join(root, dir)
    }
}

/// 普通单模块项目的初始化选项；没有 package 表时不虚构模块信息。
fn options(root: &Path, source: &str, home: Option<&Path>) -> Result<Option<String>, String> {
    let manifest = source
        .parse::<DocumentMut>()
        .map_err(|error| t!("lsp-cangjie-manifest-invalid", error = error.to_string()))?;
    let Some(package) = manifest.get("package") else {
        return Ok(None);
    };
    let name = package
        .get("name")
        .and_then(toml_edit::Item::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| t!("lsp-cangjie-manifest-invalid", error = "package.name").to_owned())?;
    let directory = |key: &str, default: &'static str| {
        package
            .get(key)
            .and_then(toml_edit::Item::as_str)
            .filter(|dir| !dir.is_empty())
            .unwrap_or(default)
    };
    let src = project_path(root, directory("src-dir", "src"));
    let target = project_path(root, directory("target-dir", "target")).join("release");
    let empty = || Json::Object(Default::default());
    let module = Json::object([
        ("name", Json::String(name.to_owned())),
        ("src_path", Json::String(uri(&src)?)),
        ("combined", Json::Bool(false)),
        ("requires", empty()),
    ]);
    let mut values = vec![
        ("multiModuleOption", Json::object([(uri(root)?, module)])),
        ("targetLib", Json::String(lsp_native_path(&target))),
        ("conditionCompileOption", empty()),
        ("singleConditionCompileOption", empty()),
        ("conditionCompilePaths", Json::Array(Vec::new())),
        ("telemetryOption", Json::Bool(false)),
    ];
    if let Some(home) = home {
        values.extend([
            ("modulesHomeOption", Json::String(lsp_native_path(home))),
            (
                "stdLibPathOption",
                Json::String(lsp_native_path(&home.join("lib/src"))),
            ),
            ("extensionPath", Json::String(lsp_native_path(home))),
        ]);
    }
    Ok(Some(Json::object(values).compact()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_sdk_program_gets_the_vendor_workaround() {
        assert!(is_server(Path::new("LSPServer")));
        assert!(is_server(Path::new("LSPServer.EXE")));
        assert!(!is_server(Path::new("LSPServer.py")));
        assert!(!is_server(Path::new("other-cangjie-language-server")));
    }

    /// SDK 的路径和项目目录都按协议要求编码，默认目录的两种写法等价。
    #[test]
    fn options_follow_the_manifest_and_sdk_layout() {
        let dir = tempfile::tempdir().unwrap();
        let root = winc_config::files::canonicalize(dir.path()).unwrap();
        let home = root.join("SDK 中文");
        for (manifest, src, target) in [
            ("[package]\nname = \"demo\"\n", "src", "target"),
            (
                "[package]\nname = \"demo\"\nsrc-dir = \"\"\ntarget-dir = \"\"\n",
                "src",
                "target",
            ),
            (
                "[package]\nname = \"demo\"\nsrc-dir = \"代码\"\ntarget-dir = \"build\"\n",
                "代码",
                "build",
            ),
        ] {
            let text = options(&root, manifest, Some(&home)).unwrap().unwrap();
            let json = Json::parse(&text).unwrap();
            let module = json
                .get("multiModuleOption")
                .and_then(|modules| modules.get(&uri(&root).unwrap()))
                .unwrap();
            assert_eq!(module.get("name").and_then(Json::as_str), Some("demo"));
            assert_eq!(
                module.get("src_path").and_then(Json::as_str),
                Some(uri(&root.join(src)).unwrap().as_str()),
            );
            assert_eq!(
                json.get("targetLib").and_then(Json::as_str),
                Some(lsp_native_path(&root.join(target).join("release")).as_str()),
            );
            assert_eq!(
                json.get("modulesHomeOption").and_then(Json::as_str),
                Some(lsp_native_path(&home).as_str()),
            );
        }
        assert!(options(&root, "[workspace]", None).unwrap().is_none());
        assert!(options(&root, "[package]", None).is_err());
    }
}
