//! `ut-shell`: getting Bash, Zsh and Fish to tell the terminal what they do.
//!
//! A terminal only sees text. To know where a command starts, how it ended
//! and which folder it ran in, the shell has to say so, with the marks
//! `ut_grid::blocks` reads. This crate starts each shell with a small
//! setup file that adds them **on top of** the user's own setup, which
//! still runs as usual. Nothing is written into the user's files.
//!
//! A shell this crate doesn't know starts plainly, without marks; the
//! terminal then works like any other.

use std::io;
use std::path::{Path, PathBuf};

/// How to start a shell: its arguments and the variables to set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

const BASH: &str = r#"# Written by Zohara Terminal each time it starts. Your own setup runs first.
[ -r /etc/bash.bashrc ] && . /etc/bash.bashrc
[ -r ~/.bashrc ] && . ~/.bashrc
__zohara_status() {
  local status=$?
  printf '\e]133;D;%s\a\e]7;file://%s%s\a' "$status" "${HOSTNAME:-}" "${PWD//%/%25}"
  return $status
}
__zohara_prompt() {
  local status=$?
  case $PS1 in
    *'133;A'*) ;;
    *) PS1='\[\e]133;A\a\]'"$PS1"'\[\e]133;B\a\]' ;;
  esac
  return $status
}
if [ "${BASH_VERSINFO[0]:-0}" -gt 5 ] || { [ "${BASH_VERSINFO[0]:-0}" -eq 5 ] && [ "${BASH_VERSINFO[1]:-0}" -ge 1 ]; }; then
  PROMPT_COMMAND=(__zohara_status "${PROMPT_COMMAND[@]}" __zohara_prompt)
else
  PROMPT_COMMAND="__zohara_status${PROMPT_COMMAND:+; ${PROMPT_COMMAND%;}}; __zohara_prompt"
fi
PS0='\e]133;C\a'"${PS0-}"
"#;

const ZSHENV: &str = r#"# Written by Zohara Terminal each time it starts. Your own setup still runs.
if [[ -n "${ZOHARA_ZDOTDIR-}" ]]; then
  export ZDOTDIR="$ZOHARA_ZDOTDIR"
else
  unset ZDOTDIR
fi
unset ZOHARA_ZDOTDIR
[[ -r "${ZDOTDIR-$HOME}/.zshenv" ]] && source "${ZDOTDIR-$HOME}/.zshenv"
if [[ -o interactive ]]; then
  __zohara_escape() {
    local text="${1//\\/\\\\}"
    text="${text//$'\n'/\\x0a}"
    text="${text//;/\\x3b}"
    text="${text//$'\a'/\\x07}"
    print -rn -- "${text//$'\e'/\\x1b}"
  }
  __zohara_status() {
    local code=$?
    print -n "\e]133;D;$code\a\e]7;file://${HOST}"
    print -rn -- "${PWD//\%/%25}"
    print -n "\a"
    return $code
  }
  __zohara_prompt() {
    local code=$?
    [[ $PS1 == *'133;A'* ]] || PS1=$'%{\e]133;A\a%}'"$PS1"$'%{\e]133;B\a%}'
    return $code
  }
  __zohara_run() {
    print -n "\e]633;E;"; __zohara_escape "$1"; print -n "\a\e]133;C\a"
  }
  # Move to the end once the user's own setup has added its hooks, so a
  # prompt theme can't replace the marked prompt.
  __zohara_settle() {
    local code=$?
    precmd_functions=(__zohara_status ${precmd_functions:#__zohara_*} __zohara_prompt)
    preexec_functions=(${preexec_functions:#__zohara_run} __zohara_run)
    unfunction __zohara_settle
    __zohara_status
    __zohara_prompt
    return $code
  }
  typeset -ga precmd_functions preexec_functions
  precmd_functions+=(__zohara_settle)
  preexec_functions+=(__zohara_run)
fi
"#;

const FISH: &str = r#"
functions -q fish_prompt; and functions -c fish_prompt __zohara_user_prompt
function fish_prompt
    printf '\e]133;A\a'
    functions -q __zohara_user_prompt; and __zohara_user_prompt
    printf '\e]133;B\a'
end
function __zohara_folder --on-event fish_prompt
    printf '\e]7;file://%s%s\a' $hostname (string replace -a '%' '%25' -- $PWD)
end
function __zohara_run --on-event fish_preexec
    printf '\e]633;E;%s\a\e]133;C\a' (string replace -a '\\' '\\\\' -- $argv[1] | string replace -a ';' '\\x3b' | string join '\\x0a')
end
function __zohara_done --on-event fish_postexec
    printf '\e]133;D;%s\a' $status
end
"#;

/// The folder the setup files go in.
pub fn default_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("zohara").join("terminal").join("shell")
}

/// Write `text` unless the file already holds exactly that. Written to a
/// neighbour first, so a shell starting at the same moment never reads half.
fn put(path: &Path, text: &str) -> io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let next = path.with_extension(format!("new{}", std::process::id()));
    std::fs::write(&next, text)?;
    std::fs::rename(&next, path)
}

/// Prepare `shell` (a path or name) to be started with marks, keeping the
/// setup files in `dir`.
pub fn launch(shell: &str, dir: &Path) -> io::Result<Launch> {
    let mut out = Launch {
        args: Vec::new(),
        env: vec![
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
            ("TERM_PROGRAM".into(), "zohara-terminal".into()),
        ],
    };
    match shell.rsplit('/').next().unwrap_or(shell) {
        "bash" => {
            let file = dir.join("bashrc");
            put(&file, BASH)?;
            out.args = vec!["--rcfile".into(), file.to_string_lossy().into_owned(), "-i".into()];
        }
        "zsh" => {
            put(&dir.join("zsh/.zshenv"), ZSHENV)?;
            if let Ok(own) = std::env::var("ZDOTDIR") {
                out.env.push(("ZOHARA_ZDOTDIR".into(), own));
            }
            out.env.push(("ZDOTDIR".into(), dir.join("zsh").to_string_lossy().into_owned()));
        }
        "fish" => out.args = vec!["--init-command".into(), FISH.trim().into()],
        _ => {}
    }
    Ok(out)
}

/// The shells installed here, from `/etc/shells`, one path per shell.
pub fn installed() -> Vec<String> {
    let text = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let mut names = Vec::new();
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| l.starts_with('/')) {
        let name = line.rsplit('/').next().unwrap_or(line);
        if !matches!(name, "nologin" | "false" | "git-shell" | "systemd-home-fallback-shell") && !names.contains(&name) && Path::new(line).exists() {
            names.push(name);
            out.push(line.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("ut-shell-{tag}-{}", std::process::id()))
    }

    #[test]
    fn each_known_shell_gets_its_setup() {
        let d = dir("kinds");
        let bash = launch("/usr/bin/bash", &d).unwrap();
        assert_eq!(bash.args[0], "--rcfile");
        assert!(d.join("bashrc").exists());
        let zsh = launch("/bin/zsh", &d).unwrap();
        assert!(zsh.env.iter().any(|(k, v)| k == "ZDOTDIR" && v.ends_with("/zsh")));
        assert_eq!(launch("fish", &d).unwrap().args[0], "--init-command");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_unknown_shell_starts_plainly() {
        let l = launch("/usr/bin/nu", &dir("unknown")).unwrap();
        assert!(l.args.is_empty());
        assert!(l.env.iter().any(|(k, _)| k == "TERM"));
    }
}
