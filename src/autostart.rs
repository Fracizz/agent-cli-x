//! 开机自启（Windows 计划任务）：查询、注册与删除。注册参数与 docs/reference.md “Start at boot” 一致。
//! 注册需要管理员权限：交互终端里弹 UAC；非交互调用只给出命令，除非显式加 `--uac`。

use crate::platform::run_cmd;

/// 开机要启动的程序：本机的 serve，或在本机运行的 hub。
#[derive(Clone, Copy, PartialEq)]
pub enum Service {
    Serve,
    Hub,
}

impl Service {
    /// 任务名。调试构建可用环境变量换名，测试时不碰本机真实的自启任务。
    pub fn task(self) -> String {
        #[allow(unused_mut)]
        let mut name = String::from("agent-cli-x");
        #[cfg(debug_assertions)]
        if let Some(n) = std::env::var("AGENT_CLI_X_TASK")
            .ok()
            .filter(|n| !n.is_empty())
        {
            name = n;
        }
        match self {
            Service::Serve => name,
            Service::Hub => format!("{name}-hub"),
        }
    }

    #[cfg(any(windows, test))]
    fn args(self) -> &'static str {
        match self {
            Service::Serve => "serve --foreground",
            Service::Hub => "hub serve",
        }
    }
}

pub enum State {
    /// 本系统不检查
    Unsupported,
    /// 无法运行 schtasks
    Unknown,
    Missing,
    /// 用户停用了任务
    Disabled,
    /// 已注册；列表为需要修正的设置，空表示一切正常
    Registered(Vec<&'static str>),
}

impl State {
    pub fn name(&self) -> &'static str {
        match self {
            State::Unsupported => "unsupported",
            State::Unknown => "unknown",
            State::Missing => "missing",
            State::Disabled => "disabled",
            State::Registered(p) if p.is_empty() => "enabled",
            State::Registered(_) => "misconfigured",
        }
    }
}

fn xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&close)? + s;
    Some(xml[s..e].trim())
}

pub fn state(service: Service) -> State {
    if !cfg!(windows) {
        return State::Unsupported;
    }
    match run_cmd("schtasks", &["/Query", "/TN", &service.task(), "/XML"]) {
        None => State::Unknown,
        Some((false, _)) => State::Missing,
        Some((true, xml)) => {
            let me = std::env::current_exe().map(|p| p.to_string_lossy().to_string());
            inspect(&xml, me.ok().as_deref())
        }
    }
}

/// 检查任务定义；`me` 是本程序路径。
fn inspect(xml: &str, me: Option<&str>) -> State {
    // 触发器里也可能有 <Enabled>，只看 <Settings> 一段
    let settings = xml
        .find("<Settings>")
        .map_or("", |i| xml[i..].split("</Settings>").next().unwrap_or(""));
    if xml_tag(settings, "Enabled") == Some("false") {
        return State::Disabled;
    }
    let mut problems = Vec::new();
    let boot = xml_tag(xml, "BootTrigger");
    if boot.is_none() || boot.and_then(|t| xml_tag(t, "Enabled")) == Some("false") {
        problems.push("missing or disabled boot trigger");
    }
    if !matches!(
        xml_tag(xml, "LogonType"),
        Some("S4U" | "Password" | "ServiceAccount")
    ) {
        problems.push("task may require an interactive logon");
    }
    if xml_tag(xml, "ExecutionTimeLimit") != Some("PT0S") {
        problems.push(
            "run-time limit not removed (stopped after 72h by default); need -ExecutionTimeLimit 0",
        );
    }
    if xml_tag(xml, "DisallowStartIfOnBatteries") != Some("false") {
        problems.push("will not start on battery; need -AllowStartIfOnBatteries");
    }
    if xml_tag(xml, "StopIfGoingOnBatteries") != Some("false") {
        problems.push("stopped when switching to battery; need -DontStopIfGoingOnBatteries");
    }
    if let (Some(cmd), Some(me)) = (xml_tag(xml, "Command"), me) {
        let norm = |s: &str| s.trim_matches('"').replace('\\', "/").to_lowercase();
        let cmd = norm(cmd);
        if cmd != norm(me) && cmd != "agent-cli-x" && cmd != "agent-cli-x.exe" {
            problems.push(
                "task program path differs from this agent-cli-x; an old version may keep running after upgrade",
            );
        }
    }
    State::Registered(problems)
}

/// PowerShell 单引号字符串。
#[cfg(any(windows, test))]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// 注册任务的脚本。`user` 是 SID，由未提权的进程传入：UAC 可能换成另一个管理员账号，
/// 而 serve 必须以原用户身份运行。
#[cfg(any(windows, test))]
fn register_script(task: &str, exe: &str, args: &str, user: &str) -> String {
    format!(
        "$ErrorActionPreference='Stop'\n\
         trap {{ [Console]::Out.Write($_.Exception.Message); exit 1 }}\n\
         $a=New-ScheduledTaskAction -Execute {exe} -Argument {args}\n\
         $t=New-ScheduledTaskTrigger -AtStartup\n\
         $p=New-ScheduledTaskPrincipal -UserId {user} -LogonType S4U -RunLevel Limited\n\
         $s=New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries \
         -DontStopIfGoingOnBatteries -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) -MultipleInstances IgnoreNew\n\
         Register-ScheduledTask -TaskName {task} -Action $a -Trigger $t -Principal $p -Settings $s -Force | Out-Null\n",
        exe = ps_quote(exe),
        args = ps_quote(args),
        user = ps_quote(user),
        task = ps_quote(task),
    )
}

/// 当前用户的 SID。不用 `USERDOMAIN\USERNAME`：从服务里启动的进程，`USERDOMAIN` 可能是
/// `WORKGROUP`，对应不到账号。写全路径，避免先找到 Git 自带的 whoami。
#[cfg(windows)]
pub fn current_user() -> crate::error::Result<String> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    run_cmd(
        &format!(r"{root}\System32\whoami.exe"),
        &["/user", "/fo", "csv", "/nh"],
    )
    .and_then(|(_, out)| sid_in(&out))
    .ok_or_else(|| crate::error::AppError::internal("cannot determine the current user's SID"))
}

/// 从 `whoami /user /fo csv /nh` 的输出（`"pc\me","S-1-5-21-..."`）里取 SID。
#[cfg(any(windows, test))]
fn sid_in(out: &str) -> Option<String> {
    out.split('"')
        .rfind(|f| f.starts_with("S-1-"))
        .map(str::to_string)
}

/// 注册（或覆盖）自启任务，需已提权。
#[cfg(windows)]
pub fn register(service: Service, user: &str) -> crate::error::Result<()> {
    use crate::error::AppError;
    let exe = std::env::current_exe()?;
    let exe = dunce::simplified(&exe).to_string_lossy().to_string();
    let script = register_script(
        &service.task(),
        &exe,
        &format!("{}{}", crate::config::home_flag(), service.args()),
        user,
    );
    // -EncodedCommand 要求 UTF-16LE 的 Base64，路径里的引号和中文都不受命令行转义影响
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = crate::util::base64(&bytes);
    let args = [
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &encoded,
    ];
    match run_cmd("powershell", &args) {
        Some((true, _)) => Ok(()),
        r => Err(AppError::io(format!(
            "registering the scheduled task failed: {}. See `Start at boot` in docs/reference.md to do it by hand",
            r.map_or("cannot run powershell".into(), |(_, out)| out
                .trim()
                .to_string())
        ))),
    }
}

/// 删除自启任务，需已提权。
#[cfg(windows)]
pub fn unregister(service: Service) -> bool {
    run_cmd("schtasks", &["/Delete", "/TN", &service.task(), "/F"]).is_some_and(|(ok, _)| ok)
}

/// 立即（重新）运行任务。hub 没有后台模式，注册后由计划任务启动。
#[cfg(windows)]
pub fn start(service: Service) -> bool {
    stop(service);
    run_cmd("schtasks", &["/Run", "/TN", &service.task()]).is_some_and(|(ok, _)| ok)
}

/// 结束任务正在运行的实例；没有在运行时什么也不做。
#[cfg(windows)]
pub fn stop(service: Service) {
    let _ = run_cmd("schtasks", &["/End", "/TN", &service.task()]);
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "<Triggers><BootTrigger><Enabled>true</Enabled></BootTrigger></Triggers>\
        <LogonType>S4U</LogonType><Settings><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\
        <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\
        <ExecutionTimeLimit>PT0S</ExecutionTimeLimit></Settings>\
        <Exec><Command>C:\\Tools\\agent-cli-x.exe</Command></Exec>";

    #[test]
    fn inspects_task_definition() {
        let me = Some("c:/tools/agent-cli-x.exe");
        assert_eq!(inspect(GOOD, me).name(), "enabled");
        assert_eq!(
            inspect(GOOD, Some("D:\\other\\agent-cli-x.exe")).name(),
            "misconfigured"
        );
        assert_eq!(
            inspect(&GOOD.replace("PT0S", "PT72H"), me).name(),
            "misconfigured"
        );
        // 任务整体停用；触发器里的 Enabled 不算
        let off = GOOD.replace("<Settings>", "<Settings><Enabled>false</Enabled>");
        assert_eq!(inspect(&off, me).name(), "disabled");
        let trigger_off = GOOD.replace("<Enabled>true", "<Enabled>false");
        assert_eq!(inspect(&trigger_off, me).name(), "misconfigured");
        for bad in [
            GOOD.replace("BootTrigger", "LogonTrigger"),
            GOOD.replace("S4U", "InteractiveToken"),
        ] {
            assert_eq!(inspect(&bad, me).name(), "misconfigured");
        }
    }

    #[test]
    fn script_quotes_paths() {
        let s = register_script(
            &Service::Serve.task(),
            r"C:\Users\O'Neil\agent-cli-x.exe",
            Service::Serve.args(),
            "S-1-5-21-1",
        );
        assert!(s.contains(r"-Execute 'C:\Users\O''Neil\agent-cli-x.exe'"));
        assert!(s.contains("-UserId 'S-1-5-21-1' -LogonType S4U -RunLevel Limited"));
        assert!(s.contains("-Argument 'serve --foreground'"));
    }

    #[test]
    fn finds_sid() {
        let out = "\"pc\\me\",\"S-1-5-21-10-20-30-500\"\r\n";
        assert_eq!(sid_in(out).as_deref(), Some("S-1-5-21-10-20-30-500"));
        assert_eq!(sid_in("Administrator"), None);
    }
}
