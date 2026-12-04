//! 登录 shell 环境的测试：只取两个标记之间的内容、丢弃 shell 自身的状态变量，以及超时与
//! 缺少标记时的失败。

use super::*;
#[cfg(unix)]
use crate::test_util::scratch;
#[cfg(unix)]
use crate::tools::format::tests::{TOOL_TIMEOUT, fake_tool};

#[test]
fn only_what_is_between_the_markers_counts() {
    let output = format!(
        "Welcome!\n{MARKER}PATH=/opt/homebrew/bin:/usr/bin\0LANG=zh_CN.UTF-8\0\
             MULTI=a\nb\0PWD=/tmp\0SHLVL=2\0=broken\0{MARKER}bye\n"
    );
    let vars = parse(output.as_bytes()).unwrap();
    let get = |name: &str| {
        vars.iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    assert_eq!(get("PATH").as_deref(), Some("/opt/homebrew/bin:/usr/bin"));
    assert_eq!(get("LANG").as_deref(), Some("zh_CN.UTF-8"));
    // 值中含换行不会被拆错；shell 自身的状态变量被排除。
    assert_eq!(get("MULTI").as_deref(), Some("a\nb"));
    assert_eq!((get("PWD"), get("SHLVL")), (None, None));
    assert_eq!(vars.len(), 3);

    assert!(parse(b"no markers").is_none());
    assert!(
        parse(format!("{MARKER}A=1\0{MARKER}").as_bytes()).is_none(),
        "没有 PATH 不算数"
    );
}

#[cfg(unix)]
#[test]
fn a_fake_login_shell_is_asked_and_waited_for() {
    // 假的 shell：像 `.zshrc` 那样先打印几行，再用 `sh` 执行传入的脚本，避免运行用户
    // 真正的 shell。
    let dir = scratch("environment");
    let shell = fake_tool(
        &dir,
        "shell",
        "echo 'Last login: today'\nexec /bin/sh -c \"$4\"",
    );
    // 这里不测超时（下面的 `stuck` 测），按模拟工具给足时间。
    let vars = login_shell(shell.as_os_str(), TOOL_TIMEOUT).unwrap();
    let get = |name: &str| vars.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    assert_eq!(get("PATH"), std::env::var_os("PATH"));
    assert_eq!(get("WINC_RESOLVING_ENVIRONMENT"), None);

    // 一直不退出的 shell（例如 `.zshrc` 在等待输入，或用 `exec` 启动了交互式程序）：
    // 到时间即放弃。
    let stuck = fake_tool(&dir, "stuck", "sleep 30");
    let started = std::time::Instant::now();
    assert!(login_shell(stuck.as_os_str(), Duration::from_millis(300)).is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
    // 只打印了其他内容，没有打印环境：应返回错误。
    let odd = fake_tool(&dir, "odd", "echo hello");
    assert!(login_shell(odd.as_os_str(), SHELL_TIMEOUT).is_err());
}

/// 回归：没有 `SHELL` 变量时固定用 `/bin/zsh`，没装 zsh 的系统上取不到环境。
#[cfg(unix)]
#[test]
fn the_account_names_the_login_shell() {
    let shell = PathBuf::from(account_shell().expect("当前用户有登录 shell"));
    assert!(shell.is_absolute() && shell.exists(), "{}", shell.display());
}

/// SDK 的环境脚本在给定目录运行，保留登录环境并取得新增的变量。
#[test]
fn cangjie_sdk_loads_its_own_environment() {
    let root = scratch("cangjie sdk");
    #[cfg(unix)]
    std::fs::write(
        root.join("envsetup.sh"),
        "echo 'SDK setup'\nexport CANGJIE_HOME=\"$PWD\"\nexport WINC_SDK_TEST=loaded\nexport PATH=\"$PWD/bin:$PATH\"\n",
    ).unwrap();
    #[cfg(windows)]
    std::fs::write(
        root.join("envsetup.bat"),
        "@echo off\r\nset \"CANGJIE_HOME=%CD%\"\r\nset \"WINC_SDK_TEST=loaded\"\r\nset \"PATH=%CD%\\bin;%PATH%\"\r\n",
    ).unwrap();
    let mut vars: Vars = std::env::vars_os().collect();
    vars.push(("WINC_SDK_BASE".into(), "base".into()));
    let sdk = cangjie_sdk(&root, &vars).unwrap();
    let get = |name: &str| {
        sdk.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_os_str())
    };
    assert_eq!(get("WINC_SDK_BASE"), Some(OsStr::new("base")));
    assert_eq!(get("WINC_SDK_TEST"), Some(OsStr::new("loaded")));
    let home = Path::new(get("CANGJIE_HOME").unwrap());
    assert_eq!(
        winc_config::files::canonicalize(home).unwrap(),
        winc_config::files::canonicalize(&root).unwrap()
    );
    assert_eq!(
        std::env::split_paths(get("PATH").unwrap()).next(),
        Some(home.join("bin"))
    );
    let shell = super::super::Shell::with_cangjie_sdk(root.clone());
    let command = shell.command(Path::new("LSPServer"));
    assert!(
        command.get_envs().any(|(name, value)| {
            name == "WINC_SDK_TEST" && value == Some(OsStr::new("loaded"))
        })
    );
    std::fs::remove_dir_all(root).unwrap();
}

/// cmd /U 的输出按 UTF-16LE 解码，变量名不区分大小写，值中的等号与代理对不丢失。
#[cfg(windows)]
#[test]
fn cmd_environment_preserves_unicode_and_equals() {
    let encode = |text: &str| {
        text.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let output = encode("=C:=C:\\work\r\nPath=C:\\SDK\\bin\r\nVALUE=仓颉😀=x\r\nEMPTY=\r\n");
    let vars = parse_cmd(&output).unwrap();
    let get = |name: &str| {
        vars.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_os_str())
    };
    assert_eq!(get("PATH"), Some(OsStr::new("C:\\SDK\\bin")));
    assert_eq!(get("value"), Some(OsStr::new("仓颉😀=x")));
    assert_eq!(get("EMPTY"), Some(OsStr::new("")));
    assert_eq!(vars.len(), 3);
    assert!(parse_cmd(&encode("VALUE=x\r\n")).is_none());
}
