//! A home of its own with a stand-in for `hermes`. Never the real ones.
#![allow(dead_code, reason = "each test file uses a part of it")]

use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bark_testkit::process::{copy_program, run, write_program};
use serde_json::Value;
use tempfile::TempDir;

/// The texts that it writes, the first but for the path of bark.
pub const CODE: &str = include_str!("../../src/plugin/__init__.py");
pub const ABOUT: &str = include_str!("../../src/plugin/plugin.yaml");

pub struct Home {
    root: TempDir,
}

impl Home {
    /// With a `hermes`, a bark, and this program next to that bark.
    pub fn new() -> Self {
        // Without a link in it, as the program names it: on a Mac the folder for temporary files is one.
        let place = std::env::temp_dir().canonicalize().unwrap();
        let home = Self {
            root: tempfile::tempdir_in(place).unwrap(),
        };
        for folder in ["bin", "other", ".hermes"] {
            fs::create_dir(home.path(folder)).unwrap();
        }
        write_program(&home.path("bin/hermes"), include_str!("hermes.py"));
        write_program(&home.path("bin/bark"), "#!/bin/sh\n");
        let program = Path::new(env!("CARGO_BIN_EXE_bark-hermes"));
        copy_program(program, &home.path("bin/bark-hermes"));
        home
    }

    pub fn without_hermes(&self) {
        fs::remove_file(self.path("bin/hermes")).unwrap();
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    pub fn text(&self, name: &str) -> String {
        self.path(name).into_os_string().into_string().unwrap()
    }

    /// Something in Hermes's folder, as it is said.
    pub fn of(&self, name: &str) -> String {
        self.text(&format!(".hermes/{name}"))
    }

    pub fn write(&self, name: &str, text: &str) {
        let file = self.path(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    pub fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path(name)).ok()
    }

    /// The settings of Hermes. JSON is YAML too.
    pub fn sets(&self, settings: &Value) {
        self.write(".hermes/config.yaml", &settings.to_string());
    }

    pub fn settings(&self) -> Value {
        serde_json::from_str(&self.read(".hermes/config.yaml").unwrap()).unwrap()
    }

    /// The two files for a bark, as they lie there.
    pub fn put(&self, bark: &str) {
        self.write(".hermes/plugins/bark/__init__.py", &code(bark));
        self.write(".hermes/plugins/bark/plugin.yaml", ABOUT);
    }

    /// With this program, this home and this `hermes`, and nothing of the real ones.
    pub fn command(&self, args: &[&str]) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        let mut command = Command::new(self.path("bin/bark-hermes"));
        command
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.root.path())
            // For the stand-in: the Python of a Mac keeps what it compiles in the home, and `all` would find that.
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .current_dir(self.path("other"));
        command
    }

    /// With what Hermes was asked, but for what changes nothing.
    pub fn changes(&self) -> Vec<String> {
        let calls = self.read("calls").unwrap_or_default();
        let asks = ["--version", "config path", "config check", "config get"];
        let asked = calls.lines().map(|line| line.split_once(": ").unwrap().1);
        asked
            .filter(|asked| !asks.iter().any(|it| asked.starts_with(it)))
            .map(Into::into)
            .collect()
    }

    /// Everything in the home but the programs and the calls, to see that nothing changed.
    pub fn all(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.root.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for file in fs::read_dir(&folder).unwrap() {
                let file = file.unwrap().path();
                if file == self.path("calls") || file == self.path("bin") {
                    continue;
                }
                let kind = fs::symlink_metadata(&file).unwrap().file_type();
                let holds = match () {
                    () if kind.is_dir() => {
                        folders.push(file.clone());
                        Vec::new()
                    }
                    () if kind.is_symlink() => {
                        let to = fs::read_link(&file).unwrap();
                        to.as_os_str().as_bytes().to_vec()
                    }
                    () if kind.is_file() => fs::read(&file).unwrap(),
                    () => Vec::new(),
                };
                found.push((file, holds));
            }
        }
        found.sort();
        found
    }
}

/// The code of the plugin for a bark with a plain path.
pub fn code(bark: &str) -> String {
    CODE.replace("/the/path/of/bark", bark)
}

#[track_caller]
pub fn said(command: &mut Command) -> String {
    let ran = run(command);
    assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

#[track_caller]
pub fn failed(ran: &Output) -> String {
    let is_failed = ran.status.code() == Some(1) && ran.stdout.is_empty();
    assert!(is_failed, "{ran:?}");
    String::from_utf8(ran.stderr.clone()).unwrap()
}
