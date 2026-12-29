//! How to connect the common assistants, ready to copy.

use crate::json::{Value, object};

/// The steps for this system. `program` is where this program is.
pub fn steps(program: &str) -> String {
    let server = || vec![("command", Value::from(program)), ("args", vec!["mcp"].into())];
    let all = |fields: Vec<(&str, Value)>| {
        Value::Object(fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect())
    };
    let file = |list: &str| indented(&object([(list, object([("bytewatch", all(server()))]))]), 1);
    let command = quoted(program);
    let claude_file = cfg_select! {
        windows => r"%APPDATA%\Claude\claude_desktop_config.json",
        target_os = "macos" => "~/Library/Application Support/Claude/claude_desktop_config.json",
        _ => "~/.config/Claude/claude_desktop_config.json",
    };
    let cursor_file = if cfg!(windows) { r"%USERPROFILE%\.cursor\mcp.json" } else { "~/.cursor/mcp.json" };
    let code = if cfg!(windows) {
        // Each terminal of Windows wants the quotation marks in another way.
        format!("Press Ctrl+Shift+P, choose \"MCP: Open User Configuration\" and add:\n\n{}", file("servers"))
    } else {
        let fields = [("name", "bytewatch".into())].into_iter().chain(server()).collect();
        format!("Run this in a terminal:\n\n    code --add-mcp {}", quoted(&all(fields).to_string()))
    };
    format!(
        "\
Connect an AI assistant to Bytewatch
====================================

Choose the assistant that you use. After that, restart it and ask, for example:
\"What is using my internet right now?\"

What the assistant reads goes to the company behind it: names of your apps, the
sites and addresses they are connected to, and open ports. It can only read.

In the settings of the Bytewatch app, under \"AI assistants (MCP)\", let it answer the
questions of assistants as well. Then answers cover everything since the app was
opened. Without that, measuring begins with the first question.


Claude Code
-----------
Run this in a terminal:

    claude mcp add --scope user bytewatch -- {command} mcp


Codex
-----
Run this in a terminal:

    codex mcp add bytewatch -- {command} mcp


VS Code
-------
{code}


Claude Desktop
--------------
Open Settings > Developer > Edit Config. That shows the file
{claude_file}
Add this to it:

{desktop}


Cursor
------
Add the same to {cursor_file}


Others
------
Most of them want the same, or ask for a command and its arguments:

    Command:   {program}
    Arguments: mcp


If a file already lists other servers, only add the part that begins with
\"bytewatch\" next to them. To disconnect, remove it again.
",
        desktop = file("mcpServers"),
    )
}

/// As one word in the terminal.
fn quoted(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/\\:._-+@".contains(c);
    if cfg!(windows) {
        // A path on Windows never contains a quotation mark.
        return if text.chars().all(plain) { text.to_owned() } else { format!("\"{text}\"") };
    }
    if text.chars().all(|c| plain(c) && c != '\\') {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// JSON that people can read. Lists stay in one line.
fn indented(value: &Value, depth: usize) -> String {
    const STEP: &str = "  ";
    let Value::Object(fields) = value else { return value.to_string() };
    let (inside, outside) = (STEP.repeat(depth + 2), STEP.repeat(depth + 1));
    let fields = fields.iter().map(|(name, value)| {
        format!("{inside}{}: {}", Value::from(name.as_str()), indented(value, depth + 1))
    });
    let start = if depth == 1 { outside.as_str() } else { "" };
    format!("{start}{{\n{}\n{outside}}}", fields.collect::<Vec<_>>().join(",\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn what_is_copied_is_correct() {
        let program = r#"/Applications/My "Apps"/bytewatch"#;
        let steps = steps(program);
        let start = steps.find("    {\n").unwrap();
        let end = start + steps[start..].find("\n    }").unwrap() + 6;
        let value = parse(&steps[start..end]).unwrap();
        let list = value.get("mcpServers").or(value.get("servers")).unwrap();
        let server = list.get("bytewatch").unwrap();
        assert_eq!(server.get("command"), Some(&program.into()));
        assert_eq!(server.get("args"), Some(&vec!["mcp"].into()));
        assert!(steps.lines().all(|line| !line.ends_with(' ')));
    }

    #[cfg(unix)]
    #[test]
    fn terminals_see_one_word() {
        assert_eq!(quoted("/opt/bytewatch"), "/opt/bytewatch");
        assert_eq!(quoted("/a b/it's"), r"'/a b/it'\''s'");
        let output = std::process::Command::new("sh");
        let mut shell = output;
        let odd = r#"/a "b" $HOME `x` \ it's"#;
        let output = shell.args(["-c", &format!("printf %s {}", quoted(odd))]).output().unwrap();
        assert_eq!(String::from_utf8(output.stdout).unwrap(), odd);
    }
}
