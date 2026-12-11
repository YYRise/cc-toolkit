//! `cck init <shell>`: a shell function named `cck` that runs cck and, when a session
//! resumed from cck's list exits, leaves the shell in that session's directory. A
//! program cannot change its shell's directory, so cck writes the directory into a
//! file the function made (`CCK_CD_FILE`, see `resume::tell_shell`), and the function
//! `cd`s there. The file only ever holds a path: the function never runs what it
//! reads.

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
}

/// For zsh and bash. `mktemp` makes the file (mode 600); without one, cck runs
/// plainly. The function keeps cck's exit status.
const POSIX: &str = r#"# cck shell integration (cck init): after a session resumed from cck's list
# exits, the shell stays in that session's directory.
cck() {
  local cck_file cck_dir cck_status
  cck_file=$(mktemp "${TMPDIR:-/tmp}/cck-cd.XXXXXX") || { command cck "$@"; return; }
  CCK_CD_FILE=$cck_file command cck "$@"
  cck_status=$?
  if [ -s "$cck_file" ]; then
    cck_dir=$(cat -- "$cck_file")
    if [ -d "$cck_dir" ]; then
      cd -- "$cck_dir" || :
    fi
  fi
  rm -f -- "$cck_file"
  return "$cck_status"
}
"#;

/// For fish (3.1 and later, for `VAR=value command`).
const FISH: &str = r#"# cck shell integration (cck init): after a session resumed from cck's list
# exits, the shell stays in that session's directory.
function cck --description 'cck, staying in the directory of a resumed session'
    set -l cck_tmp /tmp
    set -q TMPDIR; and set cck_tmp $TMPDIR
    set -l cck_file (mktemp "$cck_tmp/cck-cd.XXXXXX")
    or begin
        command cck $argv
        return
    end
    CCK_CD_FILE=$cck_file command cck $argv
    set -l cck_status $status
    if test -s "$cck_file"
        set -l cck_dir (cat -- "$cck_file")
        if test -d "$cck_dir"
            cd "$cck_dir"
        end
    end
    rm -f -- "$cck_file"
    return $cck_status
end
"#;

pub fn script(shell: Shell) -> &'static str {
    match shell {
        Shell::Zsh | Shell::Bash => POSIX,
        Shell::Fish => FISH,
    }
}
