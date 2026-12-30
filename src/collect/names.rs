//! Maps processes to the names people know them by.

/// Programs that only run scripts. The script's name says more than theirs.
const INTERPRETERS: [&str; 7] = ["node", "nodejs", "python", "ruby", "perl", "php", "java"];
const SHELLS: [&str; 9] = ["sh", "bash", "zsh", "fish", "dash", "ash", "ksh", "tcsh", "csh"];

/// Programs that start others as a formality. Naming them explains nothing.
const PLUMBING: [&str; 45] = [
    // Shells and wrappers
    "cmd",
    "powershell",
    "pwsh",
    "login",
    "su",
    "sudo",
    "doas",
    "env",
    "nice",
    "nohup",
    "timeout",
    "xargs",
    // macOS and Linux
    "launchd",
    "xpcproxy",
    "init",
    "systemd",
    "tini",
    "dumb-init",
    "docker-init",
    "runc",
    "containerd-shim",
    "containerd-shim-runc-v2",
    "conmon",
    "crun",
    "catatonit",
    "gnome-shell",
    "gnome-session-binary",
    "gnome-session-service",
    "plasmashell",
    "ksmserver",
    "xfce4-session",
    "gdm-session-worker",
    "sddm-helper",
    // Windows
    "explorer",
    "services",
    "svchost",
    "wininit",
    "winlogon",
    "userinit",
    "smss",
    "csrss",
    "conhost",
    "openconsole",
    "sihost",
    "runtimebroker",
];

/// A process in words.
#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    /// "npm"
    pub name: String,
    /// "npm (node)", or the same as `name` when no interpreter is involved.
    pub label: String,
}

/// Names a process. `arguments` is only asked for when the program runs scripts.
pub fn program(path: &str, arguments: impl FnOnce() -> Vec<String>) -> Option<Program> {
    let mut name = from_path(path)?;
    remove_control_characters(&mut name);
    let base = name.to_ascii_lowercase();
    let base = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let shell = SHELLS.contains(&base);
    let script = (shell || INTERPRETERS.contains(&base)).then(|| script(base, shell, &arguments())).flatten();
    Some(match script {
        Some(script) => Program { label: format!("{script} ({name})"), name: script },
        None => Program { label: name.clone(), name },
    })
}

/// Keeps the starters worth showing, nearest first: at most two, plus the
/// outermost one.
pub fn visible_starters(app: &str, starters: Vec<String>) -> Vec<String> {
    let mut visible: Vec<String> = Vec::new();
    for starter in starters {
        let name = starter.to_ascii_lowercase();
        let formality = PLUMBING.contains(&name.as_str()) || SHELLS.contains(&name.as_str());
        if !formality && starter != app && !visible.contains(&starter) {
            visible.push(starter);
        }
    }
    if visible.len() > 3 {
        visible.drain(2..visible.len() - 1);
    }
    visible
}

/// Name of the script an interpreter runs, if its arguments reveal one.
/// Arguments can contain secrets, so only something that looks like a plain file
/// or module name is ever returned.
fn script(interpreter: &str, shell: bool, arguments: &[String]) -> Option<String> {
    let mut arguments = arguments.iter().map(String::as_str);
    // Tools such as npm replace their arguments with a title: "npm install".
    let title = arguments.next()?.trim_start_matches('-').split(' ').next()?;
    let title = title.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let known = title.starts_with(interpreter) || SHELLS.contains(&title.as_str());
    if !known && !title.is_empty() {
        return plain_name(&title);
    }
    while let Some(argument) = arguments.next() {
        let Some(flag) = argument.strip_prefix('-') else { return script_name(argument) };
        if shell && !flag.starts_with('-') {
            if flag.contains('c') {
                return None; // The next argument is code, not a file.
            }
            if flag.ends_with('o') {
                arguments.next();
            }
            continue;
        }
        match flag {
            "m" => return plain_name(arguments.next()?),
            "c" | "e" | "E" | "p" | "pe" | "-eval" | "-print" => return None,
            "r"
            | "-require"
            | "-import"
            | "-loader"
            | "-experimental-loader"
            | "I"
            | "W"
            | "X"
            | "cp"
            | "classpath"
            | "-class-path" => {
                arguments.next();
            }
            _ => {}
        }
    }
    None
}

/// "…/npm/bin/npm-cli.js" is "npm" and "…/webpack/dist/index.js" is "webpack".
fn script_name(path: &str) -> Option<String> {
    const GENERIC: [&str; 12] =
        ["index", "main", "cli", "__main__", "run", "start", "bin", "dist", "lib", "src", "build", "."];
    path.split(['/', '\\'])
        .rev()
        .filter(|part| !part.is_empty())
        .find_map(|part| {
            let stem =
                [".js", ".cjs", ".mjs", ".ts"].iter().find_map(|end| part.strip_suffix(end)).unwrap_or(part);
            let stem = stem.trim_suffix("-cli");
            let generic = stem.split('.').next().is_none_or(|first| GENERIC.contains(&first));
            (!generic).then_some(stem)
        })
        .and_then(plain_name)
}

fn plain_name(name: &str) -> Option<String> {
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@');
    (!name.is_empty() && name.chars().count() <= 40 && name.chars().all(plain)).then(|| name.to_owned())
}

/// Behind the path of a program that sees other files than we do. The same path leads to
/// another program here, or to none.
pub const NOT_OURS: &str = " (in a container or sandbox)";

/// Helpers inside a macOS bundle are reported as the outermost app, so every
/// "Google Chrome Helper" counts towards "Google Chrome".
pub fn from_path(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if let Some(app) = parts.iter().find_map(|p| p.strip_suffix(".app")).filter(|n| !n.is_empty()) {
        return Some(app.to_owned());
    }
    // Self-updating tools live in paths like "tool/versions/1.2.3": skip up to "tool".
    let name = parts.iter().rev().find(|p| !is_version(p) && **p != "versions")?;
    let name = name.trim_suffix(" (deleted)").trim_suffix(NOT_OURS);
    let name = without_update_mark(name);
    let name = match name.len().checked_sub(4) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case(".exe") => &name[..at],
        _ => name,
    };
    (!name.is_empty()).then(|| name.to_owned())
}

/// Tools that update themselves move the running program out of the way, for example
/// to "tool.1798524415706177000.old". It is still the same tool.
fn without_update_mark(name: &str) -> &str {
    let is_time = |number: &str| number.len() > 5 && number.chars().all(|c| c.is_ascii_digit());
    let Some(moved) = name.strip_suffix(".old") else { return name };
    let tool = match moved.rsplit_once('.') {
        Some((tool, number)) if is_time(number) => tool,
        _ => moved,
    };
    if tool.is_empty() { name } else { tool }
}

/// Any program can choose its file name, so make sure it cannot send escape
/// sequences to the terminal.
pub fn remove_control_characters(name: &mut String) {
    if name.contains(char::is_control) {
        *name = name.replace(char::is_control, "\u{fffd}");
    }
}

fn is_version(part: &str) -> bool {
    let part = part.trim_prefix('v');
    part.contains('.')
        && part.starts_with(|c: char| c.is_ascii_digit())
        && part.chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(path: &str) -> String {
        from_path(path).unwrap()
    }

    #[test]
    fn groups_bundle_helpers_under_the_outer_app() {
        let helper = "/Applications/Google Chrome.app/Contents/Frameworks/X.framework/Helpers/\
                      Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper";
        assert_eq!(name(helper), "Google Chrome");
    }

    #[test]
    fn uses_the_file_name_elsewhere() {
        assert_eq!(name("/usr/bin/curl"), "curl");
        assert_eq!(name(r"C:\Program Files\Mozilla Firefox\firefox.exe"), "firefox");
        assert_eq!(name(r"C:\Windows\explorer.EXE"), "explorer");
        assert_eq!(name("/usr/lib/firefox/firefox (deleted)"), "firefox");
        assert_eq!(name("/usr/bin/curl (in a container or sandbox)"), "curl");
        assert_eq!(name("/opt/çığ/ığü"), "ığü");
    }

    #[test]
    fn a_program_keeps_its_name_while_it_is_replaced() {
        assert_eq!(name("/Users/me/.local/bin/agy.1798524415706177000.old"), "agy");
        assert_eq!(name(r"C:\Tools\sync.exe.old"), "sync");
        assert_eq!(name("/opt/python3.13.old"), "python3.13");
        assert_eq!(name("/opt/.old"), ".old");
        assert_eq!(name("/opt/report.older"), "report.older");
    }

    #[test]
    fn skips_version_directories() {
        assert_eq!(name("/Users/me/.local/share/claude/versions/2.1.358"), "claude");
        assert_eq!(name("/usr/bin/python3.13"), "python3.13");
    }

    fn running(path: &str, arguments: &[&str]) -> String {
        program(path, || arguments.iter().map(|a| (*a).to_owned()).collect()).unwrap().name
    }

    #[test]
    fn interpreters_are_named_after_their_script() {
        let node = |arguments: &[&str]| running("/usr/bin/node", arguments);
        assert_eq!(node(&["node", "/usr/lib/node_modules/npm/bin/npm-cli.js", "install"]), "npm");
        assert_eq!(node(&["npm install left-pad", "", ""]), "npm");
        assert_eq!(node(&["node", "-r", "dotenv", "./node_modules/@x/webpack/dist/index.js"]), "webpack");
        assert_eq!(node(&["node", "index.js"]), "node");
        assert_eq!(node(&["node", "-e", "secret()"]), "node");
        assert_eq!(node(&[]), "node");
        let python = |arguments: &[&str]| running("/usr/bin/python3.13", arguments);
        assert_eq!(python(&["python3", "-m", "http.server", "80"]), "http.server");
        assert_eq!(python(&["/usr/bin/python3", "-u", "/opt/sync.py"]), "sync.py");
        assert_eq!(python(&["python3", "-c", "print()"]), "python3.13");
        assert_eq!(running("/usr/bin/java", &["java", "-cp", "/a:/b", "-jar", "/opt/app.jar"]), "app.jar");
        assert_eq!(running("/bin/bash", &["bash", "-euo", "pipefail", "./deploy.sh", "x"]), "deploy.sh");
        assert_eq!(running("/bin/bash", &["sh", "-c", "curl example.com"]), "bash");
        assert_eq!(running("/bin/zsh", &["-zsh"]), "zsh");
        assert_eq!(running("/bin/zsh", &["/bin/zsh", "-lc", "curl example.com"]), "zsh");
        assert_eq!(running("/usr/bin/curl", &["curl", "https://example.com"]), "curl");
    }

    #[test]
    fn labels_mention_the_interpreter() {
        let label = |path: &str| program(path, || vec!["python3".into(), "sync.py".into()]).unwrap().label;
        assert_eq!(label("/usr/bin/python3"), "sync.py (python3)");
        assert_eq!(label("/usr/bin/git"), "git");
    }

    #[test]
    fn starters_leave_out_formalities_and_repeats() {
        let visible = |names: &[&str]| visible_starters("curl", names.iter().map(|n| (*n).into()).collect());
        assert_eq!(visible(&["zsh", "npm", "sh", "npm", "sudo", "Terminal"]), ["npm", "Terminal"]);
        assert_eq!(visible(&["a", "b", "c", "d"]), ["a", "b", "d"]);
        assert!(visible(&["curl", "Explorer", "cmd"]).is_empty());
    }

    #[test]
    fn escape_sequences_are_neutralised() {
        let mut name = "evil\x1b[2Jname\n".to_owned();
        remove_control_characters(&mut name);
        assert_eq!(name, "evil\u{fffd}[2Jname\u{fffd}");
    }

    #[test]
    fn rejects_empty_paths() {
        assert_eq!(from_path(""), None);
    }
}
