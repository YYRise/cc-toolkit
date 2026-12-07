//! The process table: `ps` for the list, plus each process's stdout and working
//! directory (`/proc` on Linux, `lsof` elsewhere).

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    /// Start time as `ps` prints it, spaces collapsed (`Mon Dec 7 13:38:01 2026`).
    /// Together with the pid it identifies the process: a reused pid starts later.
    pub start: String,
    pub command: String,
}

impl Proc {
    pub fn started(&self) -> Option<DateTime<Local>> {
        let t = NaiveDateTime::parse_from_str(&self.start, "%a %b %e %H:%M:%S %Y").ok()?;
        Local.from_local_datetime(&t).earliest()
    }
}

/// Every process visible to this user.
pub fn list() -> io::Result<Vec<Proc>> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid=,lstart=,command="])
        // English day and month names, for parsing the start time.
        .env("LC_ALL", "C")
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other("ps failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(parse_line)
        .collect())
}

/// `  123     1   123 Mon Dec  7 13:38:01 2026 /bin/zsh -c ...`: three numbers, a
/// five-word start time, then the command with its own spacing kept.
fn parse_line(line: &str) -> Option<Proc> {
    let mut rest = line;
    let mut fields = Vec::with_capacity(8);
    for _ in 0..8 {
        let t = rest.trim_start();
        let end = t.find(char::is_whitespace).unwrap_or(t.len());
        if end == 0 {
            return None;
        }
        fields.push(&t[..end]);
        rest = &t[end..];
    }
    let command = rest.trim().to_string();
    if command.is_empty() {
        return None;
    }
    Some(Proc {
        pid: fields[0].parse().ok()?,
        ppid: fields[1].parse().ok()?,
        pgid: fields[2].parse().ok()?,
        start: fields[3..8].join(" "),
        command,
    })
}

/// Where a process writes its stdout and where it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    pub stdout: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
}

#[cfg(target_os = "linux")]
pub fn files(pids: &[i32]) -> HashMap<i32, Files> {
    pids.iter()
        .map(|&pid| {
            let link = |name: &str| std::fs::read_link(format!("/proc/{pid}/{name}")).ok();
            (
                pid,
                Files {
                    stdout: link("fd/1"),
                    cwd: link("cwd"),
                },
            )
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
pub fn files(pids: &[i32]) -> HashMap<i32, Files> {
    if pids.is_empty() {
        return HashMap::new();
    }
    let list = pids
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // `-a` ANDs the filters; `-w` hides warnings. Exit status is 1 when some pid is
    // gone, so it is ignored.
    Command::new("lsof")
        .args(["-a", "-w", "-p", &list, "-d", "1,cwd", "-Fpfn"])
        .output()
        .map(|out| parse_lsof(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

/// `lsof -F pfn` output: `p<pid>`, then `f<fd>` / `n<name>` pairs.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn parse_lsof(out: &str) -> HashMap<i32, Files> {
    let mut map: HashMap<i32, Files> = HashMap::new();
    let (mut pid, mut fd) = (None, String::new());
    for line in out.lines() {
        let (tag, value) = line.split_at(line.len().min(1));
        match tag {
            "p" => pid = value.parse().ok(),
            "f" => fd = value.to_string(),
            "n" => {
                let Some(pid) = pid else { continue };
                let entry = map.entry(pid).or_default();
                match fd.as_str() {
                    "1" => entry.stdout = Some(PathBuf::from(value)),
                    "cwd" => entry.cwd = Some(PathBuf::from(value)),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    map
}

/// Sends `sig` to process group `pgid`. Refuses pgid 0 and 1: `kill(0)` means our own
/// group, `kill(-1)` every process we may signal.
pub fn signal_group(pgid: i32, sig: libc::c_int) -> io::Result<()> {
    if pgid <= 1 {
        return Err(io::Error::other(format!("refusing process group {pgid}")));
    }
    // SAFETY: kill() has no memory-safety preconditions.
    if unsafe { libc::kill(-pgid, sig) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ps_lines() {
        let p =
            parse_line("  123     1   120 Mon Dec  7 13:38:01 2026 /bin/zsh -c  'a  b'  ").unwrap();
        assert_eq!((p.pid, p.ppid, p.pgid), (123, 1, 120));
        assert_eq!(p.start, "Mon Dec 7 13:38:01 2026");
        assert_eq!(p.command, "/bin/zsh -c  'a  b'");
        let t = p.started().unwrap();
        assert_eq!(t.format("%m-%d %H:%M:%S").to_string(), "12-07 13:38:01");
        assert!(parse_line("  123 1 120 Mon Dec 7 13:38:01 2026").is_none());
        assert!(parse_line("x 1 1 Mon Dec 7 13:38:01 2026 sh").is_none());
    }

    #[test]
    fn parses_lsof_output() {
        let m = parse_lsof("p10\nfcwd\nn/work\nf1\nn/tmp/a.output\np11\nfcwd\nn/\n");
        assert_eq!(m[&10].stdout, Some(PathBuf::from("/tmp/a.output")));
        assert_eq!(m[&10].cwd, Some(PathBuf::from("/work")));
        assert_eq!(m[&11].stdout, None);
    }

    #[test]
    fn lists_this_process() {
        let me = std::process::id() as i32;
        let procs = list().unwrap();
        let p = procs.iter().find(|p| p.pid == me).unwrap();
        assert!(p.started().is_some());
        assert!(files(&[me])[&me].cwd.is_some());
    }

    #[test]
    fn never_signals_own_or_all_groups() {
        assert!(signal_group(0, 0).is_err());
        assert!(signal_group(1, 0).is_err());
        assert!(signal_group(-5, 0).is_err());
    }
}
