//! 仓颉语言服务器的项目初始化。
//!
//! SDK 1.0.6 在客户端声明诊断版本支持时访问未赋值的 `std::optional`，打开文件即可能崩溃。
//! 因此该服务器使用不带版本的诊断；参见官方 v1.0.6 的 `ArkLanguageServer::ReadyForDiagnostics`。

use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::process::Command;

use toml_edit::DocumentMut;

use crate::{file_uri, json};

/// 官方 SDK 的服务器程序（Windows 的扩展名不参与比较）。
pub(super) fn is_server(command: &Command) -> bool {
    Path::new(command.get_program()).file_stem() == Some("LSPServer".as_ref())
}

/// 从 SDK 环境和项目清单构造初始化参数。目前支持普通单模块项目。
/// 没有清单时沿用服务器的默认包模式。
pub(super) fn initialization_options(root: &Path, command: &Command) -> io::Result<Option<String>> {
    let source = match std::fs::read_to_string(root.join("cjpm.toml")) {
        Ok(source) => source,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let manifest = source.parse::<DocumentMut>().map_err(io::Error::other)?;
    let Some(package) = manifest.get("package") else {
        return Ok(None);
    };
    let name = package
        .get("name")
        .and_then(toml_edit::Item::as_str)
        .ok_or_else(|| io::Error::other("cjpm.toml: missing package.name"))?;
    let src = package
        .get("src-dir")
        .and_then(toml_edit::Item::as_str)
        .unwrap_or("src");
    let target = package
        .get("target-dir")
        .and_then(toml_edit::Item::as_str)
        .unwrap_or("target");
    let home = command
        .get_envs()
        .find_map(|(key, value)| (key == "CANGJIE_HOME").then_some(value).flatten())
        .map(std::ffi::OsStr::to_owned)
        .or_else(|| std::env::var_os("CANGJIE_HOME"));
    let mut out = String::from(r#"{"multiModuleOption":{"#);
    json::string(&mut out, &uri(root)?);
    out.push_str(r#": {"name":"#);
    json::string(&mut out, name);
    out.push_str(r#","src_path":"#);
    json::string(&mut out, &uri(&root.join(src))?);
    out.push_str(r#","combined":false,"requires":{}}},"targetLib":"#);
    json::string(
        &mut out,
        &root.join(target).join("release").to_string_lossy(),
    );
    out.push_str(r#","conditionCompileOption":{},"singleConditionCompileOption":{},"conditionCompilePaths":[],"telemetryOption":false"#);
    if let Some(home) = home {
        let home = Path::new(&home);
        for (key, path) in [
            ("modulesHomeOption", home.to_path_buf()),
            ("stdLibPathOption", home.join("lib/src")),
            ("extensionPath", home.to_path_buf()),
        ] {
            let _ = write!(out, ",\"{key}\":");
            json::string(&mut out, &path.to_string_lossy());
        }
    }
    out.push('}');
    Ok(Some(out))
}

fn uri(path: &Path) -> io::Result<String> {
    file_uri(path).ok_or_else(|| io::Error::other("Invalid Cangjie module path"))
}
