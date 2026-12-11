// Copyright 2018-2026 the Deno authors. MIT license.
#![allow(
  clippy::useless_vec,
  reason = "svec! macro creates Vec<String> for test inputs"
)]
// Ported from cli/args/flags.rs `mod tests` (the clap parity contract) to run
// against the zero-cost parser via `convert::flags_from_vec`. A few tests that
// need CLI-side state (cwd resolution, env vars, the bare-run fast path) are
// skipped inline and stay in cli/args/flags.rs.

use std::net::SocketAddr;
use std::num::NonZeroU8;
use std::num::NonZeroU32;
use std::num::NonZeroUsize;

use pretty_assertions::assert_eq;

use crate::CliErrorKind;
use crate::convert::escape_and_split_commas;
use crate::convert::flags_from_vec;
use crate::flags::*;

/// Creates a Vec<String> from string literals.
macro_rules! svec {
  ($($x:expr),* $(,)?) => {
    vec![$($x.to_string()),*]
  };
}

#[test]
fn global_flags() {
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "--log-level", "debug", "--quiet", "run", "script.ts"]);

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string()
      )),
      log_level: Some(Level::Error),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
  #[rustfmt::skip]
    let r2 = flags_from_vec(svec!["ende", "run", "--log-level", "debug", "--quiet", "script.ts"]);
  let flags2 = r2.unwrap();
  assert_eq!(flags2, flags);
}

#[test]
fn crlf_shebang_arg() {
  // A script saved with CRLF line endings whose first line is
  // `#!/usr/bin/env -S ende run --allow-net` is invoked by the kernel as
  // roughly `ende run --allow-net\r script.ts`. The stray `\r` on the last
  // shebang token must not break flag parsing.
  let r = flags_from_vec(svec!["ende", "run", "--allow-net\r", "script.ts"]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string()
      )),
      permissions: PermissionFlags {
        allow_net: Some(vec![]),
        ..PermissionFlags::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn upgrade() {
  let r = flags_from_vec(svec!["ende", "upgrade", "--dry-run", "--force"]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
        force: true,
        dry_run: true,
        no_delta: false,
        version: None,
        output: None,
        checksum: None,
        pr: None,
        branch: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn upgrade_with_output_flag() {
  let r = flags_from_vec(svec!["ende", "upgrade", "--output", "example.txt"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
        force: false,
        dry_run: false,
        no_delta: false,
        version: None,
        output: Some(String::from("example.txt")),
        checksum: None,
        pr: None,
        branch: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn version() {
  let r = flags_from_vec(svec!["ende", "--version"]);
  assert_eq!(r.unwrap_err().kind, CliErrorKind::DisplayVersion);
  let r = flags_from_vec(svec!["ende", "-V"]);
  assert_eq!(r.unwrap_err().kind, CliErrorKind::DisplayVersion);
}

#[test]
fn run_reload() {
  let r = flags_from_vec(svec!["ende", "run", "-r", "script.ts"]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string()
      )),
      reload: true,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_watch() {
  let r = flags_from_vec(svec!["ende", "run", "--watch", "script.ts"]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![],
        no_clear_screen: false,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r =
    flags_from_vec(svec!["ende", "--watch", "--no-clear-screen", "script.ts"]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![],
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--watch-hmr",
    "--no-clear-screen",
    "script.ts"
  ]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: true,
        paths: vec![],
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--unstable-hmr",
    "--no-clear-screen",
    "script.ts"
  ]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: true,
        paths: vec![],
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--watch-hmr=foo.txt",
    "--no-clear-screen",
    "script.ts"
  ]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: true,
        paths: vec![String::from("foo.txt")],
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "run", "--hmr", "--watch", "script.ts"]);
  assert!(r.is_err());
}

#[test]
fn watch_subcommand() {
  // `deno watch script.ts` is an alias for `deno run --watch-hmr script.ts`.
  let r = flags_from_vec(svec!["ende", "watch", "script.ts"]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: true,
        paths: vec![],
        no_clear_screen: false,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  // Additional watched paths and watch options are still respected.
  let r = flags_from_vec(svec![
    "ende",
    "watch",
    "--watch-hmr=foo.txt",
    "--no-clear-screen",
    "--watch-exclude=bar.txt",
    "script.ts"
  ]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: true,
        paths: vec![String::from("foo.txt")],
        no_clear_screen: true,
        exclude: vec![String::from("bar.txt")],
      }),
      ..Flags::default()
    }
  );

  // `--watch-exclude` is honored even without an explicit `--watch-hmr` flag.
  let r = flags_from_vec(svec![
    "ende",
    "watch",
    "--watch-exclude=bar.txt",
    "script.ts"
  ]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: true,
        paths: vec![],
        no_clear_screen: false,
        exclude: vec![String::from("bar.txt")],
      }),
      ..Flags::default()
    }
  );

  // Reading from stdin while watching is not supported.
  let r = flags_from_vec(svec!["ende", "watch", "-"]);
  assert!(r.is_err());
}

#[test]
fn run_watch_with_external() {
  let r = flags_from_vec(svec!["ende", "--watch=file1,file2", "script.ts"]);
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("file1"), String::from("file2")],
        no_clear_screen: false,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn run_watch_with_no_clear_screen() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--watch",
    "--no-clear-screen",
    "script.ts"
  ]);

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![],
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn run_watch_with_excluded_paths() {
  let r = flags_from_vec(svec!(
    "ende",
    "--watch",
    "--watch-exclude=foo",
    "script.ts"
  ));

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![],
        no_clear_screen: false,
        exclude: vec![String::from("foo")],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!(
    "ende",
    "run",
    "--watch=foo",
    "--watch-exclude=bar",
    "script.ts"
  ));
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("foo")],
        no_clear_screen: false,
        exclude: vec![String::from("bar")],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--watch",
    "--watch-exclude=foo,bar",
    "script.ts"
  ]);

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![],
        no_clear_screen: false,
        exclude: vec![String::from("foo"), String::from("bar")],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "--watch=foo,bar",
    "--watch-exclude=baz,qux",
    "script.ts"
  ]);

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("foo"), String::from("bar")],
        no_clear_screen: false,
        exclude: vec![String::from("baz"), String::from("qux"),],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn run_watch_with_stdin_is_error() {
  // `--watch` and `--watch-hmr` cannot be combined with reading from stdin,
  // previously `--watch-hmr -` panicked and `--watch -` was silently ignored.
  for watch_flag in ["--watch", "--watch-hmr", "--unstable-hmr"] {
    let r = flags_from_vec(svec!["ende", "run", watch_flag, "-"]);
    assert!(r.is_err(), "expected conflict for {watch_flag}");
  }

  // a regular script with the same flags must still parse fine
  let r = flags_from_vec(svec!["ende", "run", "--watch-hmr", "script.ts"]);
  assert!(r.is_ok());
}

#[test]
fn run_reload_allow_write() {
  let r =
    flags_from_vec(svec!["ende", "run", "-r", "--allow-write", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      reload: true,
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string()
      )),
      permissions: PermissionFlags {
        allow_write: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_coverage() {
  let r = flags_from_vec(svec!["ende", "run", "--coverage=foo", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: false,
        coverage_dir: Some("foo".to_string()),
        print_task_list: false,
      }),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_v8_flags() {
  let r = flags_from_vec(svec!["ende", "run", "--v8-flags=--help"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default("_".to_string())),
      v8_flags: svec!["--help"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--v8-flags=--expose-gc,--gc-stats=1",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      v8_flags: svec!["--expose-gc", "--gc-stats=1"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "run", "--v8-flags=--expose-gc"]);
  assert!(r.is_ok());
}

#[test]
fn serve_flags() {
  let r = flags_from_vec(svec!["ende", "serve", "main.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Serve(ServeFlags::new_default(
        "main.ts".to_string(),
        8000,
        "0.0.0.0"
      )),
      permissions: PermissionFlags {
        allow_net: None,
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
  let r = flags_from_vec(svec!["ende", "serve", "--port", "5000", "main.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Serve(ServeFlags::new_default(
        "main.ts".to_string(),
        5000,
        "0.0.0.0"
      )),
      permissions: PermissionFlags {
        allow_net: None,
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
  let r = flags_from_vec(svec![
    "ende",
    "serve",
    "--port",
    "5000",
    "--allow-net=example.com",
    "main.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Serve(ServeFlags::new_default(
        "main.ts".to_string(),
        5000,
        "0.0.0.0"
      )),
      permissions: PermissionFlags {
        allow_net: Some(vec!["example.com".to_string(),]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
  let r = flags_from_vec(svec![
    "ende",
    "serve",
    "--port",
    "5000",
    "--allow-net",
    "main.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Serve(ServeFlags::new_default(
        "main.ts".to_string(),
        5000,
        "0.0.0.0"
      )),
      permissions: PermissionFlags {
        allow_net: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn has_permission() {
  let r = flags_from_vec(svec!["ende", "--allow-read", "x.ts"]);
  assert_eq!(r.unwrap().has_permission(), true);

  let r = flags_from_vec(svec!["ende", "run", "--deny-read", "x.ts"]);
  assert_eq!(r.unwrap().has_permission(), true);

  let r = flags_from_vec(svec!["ende", "run", "x.ts"]);
  assert_eq!(r.unwrap().has_permission(), false);
}

#[test]
fn has_permission_in_argv() {
  let r = flags_from_vec(svec!["ende", "run", "x.ts", "--allow-read"]);
  assert_eq!(r.unwrap().has_permission_in_argv(), true);

  let r = flags_from_vec(svec!["ende", "x.ts", "--deny-read"]);
  assert_eq!(r.unwrap().has_permission_in_argv(), true);

  let r = flags_from_vec(svec!["ende", "run", "x.ts"]);
  assert_eq!(r.unwrap().has_permission_in_argv(), false);
}

#[test]
fn script_args() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-net",
    "gist.ts",
    "--title",
    "X"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "gist.ts".to_string()
      )),
      argv: svec!["--title", "X"],
      permissions: PermissionFlags {
        allow_net: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_all() {
  let r = flags_from_vec(svec!["ende", "run", "--allow-all", "gist.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "gist.ts".to_string()
      )),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_read() {
  let r = flags_from_vec(svec!["ende", "run", "--allow-read", "gist.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "gist.ts".to_string()
      )),
      permissions: PermissionFlags {
        allow_read: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn short_permission_flags() {
  let r = flags_from_vec(svec!["ende", "run", "-RNESWI", "gist.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "gist.ts".to_string()
      )),
      permissions: PermissionFlags {
        allow_read: Some(vec![]),
        allow_write: Some(vec![]),
        allow_env: Some(vec![]),
        allow_import: Some(vec![]),
        allow_net: Some(vec![]),
        allow_sys: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_read() {
  let r = flags_from_vec(svec!["ende", "--deny-read", "gist.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "gist.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      permissions: PermissionFlags {
        deny_read: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn double_hyphen() {
  // notice that flags passed after double dash will not
  // be parsed to Flags but instead forwarded to
  // script args as Ende.args
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-write",
    "script.ts",
    "--",
    "-D",
    "--allow-net"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      argv: svec!["--", "-D", "--allow-net"],
      permissions: PermissionFlags {
        allow_write: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn fmt() {
  let r = flags_from_vec(svec!["ende", "fmt", "script_1.ts", "script_2.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec!["script_1.ts".to_string(), "script_2.ts".to_string()],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "fmt", "--permit-no-files", "--check"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: true,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: true,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "fmt"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "fmt", "--watch"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      watch: Some(Default::default()),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "fmt",
    "--watch",
    "--no-clear-screen",
    "--unstable-css",
    "--unstable-html",
    "--unstable-component",
    "--unstable-yaml",
    "--unstable-sql"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: true,
        unstable_sql: true,
      }),
      watch: Some(WatchFlagsWithPaths {
        paths: vec![],
        hmr: false,
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "fmt",
    "--check",
    "--watch",
    "foo.ts",
    "--ignore=bar.js"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: true,
        fail_fast: false,
        files: FileFlags {
          include: vec!["foo.ts".to_string()],
          ignore: vec!["bar.js".to_string()],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      watch: Some(Default::default()),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "fmt", "--config", "ende.jsonc"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      config_flag: ConfigFlag::Path("ende.jsonc".to_string()),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "fmt",
    "--config",
    "ende.jsonc",
    "--watch",
    "foo.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec!["foo.ts".to_string()],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      config_flag: ConfigFlag::Path("ende.jsonc".to_string()),
      watch: Some(Default::default()),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "fmt",
    "--use-tabs",
    "--line-width",
    "60",
    "--indent-width",
    "4",
    "--single-quote",
    "--prose-wrap",
    "never",
    "--no-semicolons",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: Some(true),
        line_width: Some(NonZeroU32::new(60).unwrap()),
        indent_width: Some(NonZeroU8::new(4).unwrap()),
        single_quote: Some(true),
        prose_wrap: Some("never".to_string()),
        no_semicolons: Some(true),
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      ..Flags::default()
    }
  );

  // try providing =false to the booleans
  let r = flags_from_vec(svec![
    "ende",
    "fmt",
    "--use-tabs=false",
    "--single-quote=false",
    "--no-semicolons=false",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: Some(false),
        line_width: None,
        indent_width: None,
        single_quote: Some(false),
        prose_wrap: None,
        no_semicolons: Some(false),
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      ..Flags::default()
    }
  );

  // --no-editorconfig opts out of reading .editorconfig
  let r = flags_from_vec(svec!["ende", "fmt", "--no-editorconfig"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: true,
        unstable_component: false,
        unstable_sql: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "fmt", "--ext", "html"]);
  assert!(r.is_err());
  let r = flags_from_vec(svec!["ende", "fmt", "--ext", "html", "./**"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Fmt(FmtFlags {
        check: false,
        fail_fast: false,
        files: FileFlags {
          include: vec!["./**".to_string()],
          ignore: vec![],
        },
        permit_no_files: false,
        use_tabs: None,
        line_width: None,
        indent_width: None,
        single_quote: None,
        prose_wrap: None,
        no_semicolons: None,
        no_editorconfig: false,
        unstable_component: false,
        unstable_sql: false,
      }),
      ext: Some("html".to_string()),
      ..Flags::default()
    }
  );
}

#[test]
fn lint() {
  let r = flags_from_vec(svec!["ende", "lint", "script_1.ts", "script_2.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec!["script_1.ts".to_string(), "script_2.ts".to_string(),],
          ignore: vec![],
        },
        fix: false,
        rules: false,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: false,
        compact: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "lint",
    "--permit-no-files",
    "--allow-import",
    "--watch",
    "script_1.ts",
    "script_2.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec!["script_1.ts".to_string(), "script_2.ts".to_string()],
          ignore: vec![],
        },
        fix: false,
        rules: false,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: true,
        json: false,
        compact: false,
      }),
      permissions: PermissionFlags {
        allow_import: Some(vec![]),
        ..Default::default()
      },
      watch: Some(Default::default()),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "lint",
    "--watch",
    "--no-clear-screen",
    "script_1.ts",
    "script_2.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec!["script_1.ts".to_string(), "script_2.ts".to_string()],
          ignore: vec![],
        },
        fix: false,
        rules: false,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: false,
        compact: false,
      }),
      watch: Some(WatchFlagsWithPaths {
        paths: vec![],
        hmr: false,
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "lint",
    "--fix",
    "--ignore=script_1.ts,script_2.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec![],
          ignore: vec!["script_1.ts".to_string(), "script_2.ts".to_string()],
        },
        fix: true,
        rules: false,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: false,
        compact: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "lint", "--rules"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        fix: false,
        rules: true,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: false,
        compact: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "lint",
    "--rules",
    "--rules-tags=recommended"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        fix: false,
        rules: true,
        maybe_rules_tags: Some(svec!["recommended"]),
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: false,
        compact: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "lint",
    "--rules-tags=",
    "--rules-include=ban-untagged-todo,no-undef",
    "--rules-exclude=no-const-assign"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        fix: false,
        rules: false,
        maybe_rules_tags: Some(svec![""]),
        maybe_rules_include: Some(svec!["ban-untagged-todo", "no-undef"]),
        maybe_rules_exclude: Some(svec!["no-const-assign"]),
        permit_no_files: false,
        json: false,
        compact: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "lint", "--json", "script_1.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec!["script_1.ts".to_string()],
          ignore: vec![],
        },
        fix: false,
        rules: false,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: true,
        compact: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "lint",
    "--config",
    "Deno.jsonc",
    "--json",
    "script_1.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec!["script_1.ts".to_string()],
          ignore: vec![],
        },
        fix: false,
        rules: false,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: true,
        compact: false,
      }),
      config_flag: ConfigFlag::Path("Deno.jsonc".to_string()),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "lint",
    "--config",
    "Deno.jsonc",
    "--compact",
    "script_1.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Lint(LintFlags {
        files: FileFlags {
          include: vec!["script_1.ts".to_string()],
          ignore: vec![],
        },
        fix: false,
        rules: false,
        maybe_rules_tags: None,
        maybe_rules_include: None,
        maybe_rules_exclude: None,
        permit_no_files: false,
        json: false,
        compact: true,
      }),
      config_flag: ConfigFlag::Path("Deno.jsonc".to_string()),
      ..Flags::default()
    }
  );
}

#[test]
fn types() {
  let r = flags_from_vec(svec!["ende", "types"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Types,
      ..Flags::default()
    }
  );
}

#[test]
fn cache() {
  let r = flags_from_vec(svec!["ende", "cache", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Cache(CacheFlags {
        files: svec!["script.ts"],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "cache", "--env-file", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Cache(CacheFlags {
        files: svec!["script.ts"],
      }),
      env_file: Some(svec![".env"]),
      env_file_default: true,
      ..Flags::default()
    }
  );
}

#[test]
fn check() {
  let r = flags_from_vec(svec!["ende", "check", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Check(CheckFlags {
        files: svec!["script.ts"],
        doc: false,
        doc_only: false,
        check_js: false,
        json: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "check"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Check(CheckFlags {
        files: svec!["."],
        doc: false,
        doc_only: false,
        check_js: false,
        json: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "check", "--doc", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Check(CheckFlags {
        files: svec!["script.ts"],
        doc: true,
        doc_only: false,
        check_js: false,
        json: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "check", "--doc-only", "markdown.md"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Check(CheckFlags {
        files: svec!["markdown.md"],
        doc: false,
        doc_only: true,
        check_js: false,
        json: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  // `--doc` and `--doc-only` are mutually exclusive
  let r =
    flags_from_vec(svec!["ende", "check", "--doc", "--doc-only", "script.ts"]);
  assert!(r.is_err());

  for all_flag in ["--remote", "--all"] {
    let r = flags_from_vec(svec!["ende", "check", all_flag, "script.ts"]);
    assert_eq!(
      r.unwrap(),
      Flags {
        subcommand: EndeSubcommand::Check(CheckFlags {
          files: svec!["script.ts"],
          doc: false,
          doc_only: false,
          check_js: false,
          json: false,
        }),
        type_check_mode: TypeCheckMode::All,
        code_cache_enabled: true,
        ..Flags::default()
      }
    );

    let r = flags_from_vec(svec![
      "ende",
      "check",
      all_flag,
      "--no-remote",
      "script.ts"
    ]);
    assert!(r.is_err());
  }

  let r = flags_from_vec(svec!["ende", "check", "--check-js", "script.js"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Check(CheckFlags {
        files: svec!["script.js"],
        doc: false,
        doc_only: false,
        check_js: true,
        json: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "check", "--desktop", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Check(CheckFlags {
        files: svec!["script.ts"],
        doc: false,
        doc_only: false,
        check_js: false,
        json: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      internal: InternalFlags {
        is_desktop: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn info() {
  let r = flags_from_vec(svec!["ende", "info", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        json: false,
        file: Some("script.ts".to_string()),
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "info", "--reload", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        json: false,
        file: Some("script.ts".to_string()),
      }),
      reload: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "info", "--json", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        json: true,
        file: Some("script.ts".to_string()),
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "info"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        json: false,
        file: None
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "info", "--json"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        json: true,
        file: None
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "info",
    "--no-remote",
    "--config",
    "tsconfig.json"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        json: false,
        file: None
      }),
      config_flag: ConfigFlag::Path("tsconfig.json".to_owned()),
      no_remote: true,
      ..Flags::default()
    }
  );
}

#[test]
fn tsconfig() {
  let r =
    flags_from_vec(svec!["ende", "run", "-c", "tsconfig.json", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      config_flag: ConfigFlag::Path("tsconfig.json".to_owned()),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn eval() {
  let r = flags_from_vec(svec!["ende", "eval", "'console.log(\"hello\")'"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Eval(EvalFlags {
        print: false,
        code: "'console.log(\"hello\")'".to_string(),
      }),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn eval_p() {
  let r = flags_from_vec(svec!["ende", "eval", "-p", "1+2"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Eval(EvalFlags {
        print: true,
        code: "1+2".to_string(),
      }),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn eval_typescript() {
  let r = flags_from_vec(svec![
    "ende",
    "eval",
    "--ext=ts",
    "'console.log(\"hello\")'"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Eval(EvalFlags {
        print: false,
        code: "'console.log(\"hello\")'".to_string(),
      }),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ext: Some("ts".to_string()),
      ..Flags::default()
    }
  );
}

#[test]
fn eval_with_flags() {
  // (Ende only.) `--lock` takes its path after `=`.
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "eval", "--import-map", "import_map.json", "--no-remote", "--config", "tsconfig.json", "--no-check", "--reload", "--lock=lock.json", "--cert", "example.crt", "--cached-only", "--location", "https:foo", "--v8-flags=--help", "--seed", "1", "--inspect=127.0.0.1:9229", "--env=.example.env", "42"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Eval(EvalFlags {
        print: false,
        code: "42".to_string(),
      }),
      import_map_path: Some("import_map.json".to_string()),
      no_remote: true,
      config_flag: ConfigFlag::Path("tsconfig.json".to_owned()),
      type_check_mode: TypeCheckMode::None,
      reload: true,
      lock: Some(String::from("lock.json")),
      ca_data: Some(CaData::File("example.crt".to_string())),
      cached_only: true,
      location: Some(Url::parse("https://foo/").unwrap()),
      v8_flags: svec!["--help", "--random-seed=1"],
      seed: Some(1),
      inspect: Some("127.0.0.1:9229".parse().unwrap()),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      env_file: Some(vec![".example.env".to_owned()]),
      ..Flags::default()
    }
  );
}

#[test]
fn eval_allow_flags_are_accepted_and_deny_flags_kept() {
  // eval allows everything, so its allow flags change nothing and must not
  // conflict with that; its deny flags still apply.
  let r = flags_from_vec(svec![
    "ende",
    "eval",
    "--allow-write",
    "--allow-read=.",
    "--deny-write=./ext",
    "42"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Eval(EvalFlags {
        print: false,
        code: "42".to_string(),
      }),
      permissions: PermissionFlags {
        allow_all: true,
        deny_write: Some(svec!["./ext"]),
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn eval_args() {
  let r = flags_from_vec(svec![
    "ende",
    "eval",
    "console.log(Deno.args)",
    "arg1",
    "arg2"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Eval(EvalFlags {
        print: false,
        code: "console.log(Deno.args)".to_string(),
      }),
      argv: svec!["arg1", "arg2"],
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn repl() {
  let r = flags_from_vec(svec!["ende"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: None,
        eval: None,
        is_default_command: true,
        json: false,
      }),
      unsafely_ignore_certificate_errors: None,
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn repl_trace_ops() {
  // Lightly test this undocumented flag
  let r = flags_from_vec(svec!["ende", "repl", "--trace-ops"]);
  assert_eq!(r.unwrap().trace_ops, Some(vec![]));
  let r = flags_from_vec(svec!["ende", "repl", "--trace-ops=http,websocket"]);
  assert_eq!(
    r.unwrap().trace_ops,
    Some(vec!["http".to_string(), "websocket".to_string()])
  );
}

#[test]
fn repl_with_flags() {
  // (Ende only.) `--lock` takes its path after `=`.
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "repl", "-A", "--import-map", "import_map.json", "--no-remote", "--config", "tsconfig.json", "--reload", "--lock=lock.json", "--cert", "example.crt", "--cached-only", "--location", "https:foo", "--v8-flags=--help", "--seed", "1", "--inspect=127.0.0.1:9229", "--unsafely-ignore-certificate-errors", "--env=.example.env"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: None,
        eval: None,
        is_default_command: false,
        json: false,
      }),
      import_map_path: Some("import_map.json".to_string()),
      no_remote: true,
      config_flag: ConfigFlag::Path("tsconfig.json".to_owned()),
      type_check_mode: TypeCheckMode::None,
      reload: true,
      lock: Some(String::from("lock.json")),
      ca_data: Some(CaData::File("example.crt".to_string())),
      cached_only: true,
      location: Some(Url::parse("https://foo/").unwrap()),
      v8_flags: svec!["--help", "--random-seed=1"],
      seed: Some(1),
      inspect: Some("127.0.0.1:9229".parse().unwrap()),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      env_file: Some(vec![".example.env".to_owned()]),
      unsafely_ignore_certificate_errors: Some(vec![]),
      ..Flags::default()
    }
  );
}

#[test]
fn repl_with_eval_flag() {
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "repl", "--allow-write", "--eval", "console.log('hello');"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: None,
        eval: Some("console.log('hello');".to_string()),
        is_default_command: false,
        json: false,
      }),
      permissions: PermissionFlags {
        allow_write: Some(vec![]),
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn repl_with_eval_file_flag() {
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "repl", "--eval-file=./a.js,./b.ts,https://docs.ende.sh/hello_world.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: Some(vec![
          "./a.js".to_string(),
          "./b.ts".to_string(),
          "https://docs.ende.sh/hello_world.ts".to_string()
        ]),
        eval: None,
        is_default_command: false,
        json: false,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn repl_with_eval_file_flag_no_equals() {
  // Test without equals sign (for hashbang usage)
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "repl", "--eval-file", "./script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: Some(vec!["./script.ts".to_string()]),
        eval: None,
        is_default_command: false,
        json: false,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn repl_with_eval_file_flag_multiple() {
  // Test multiple --eval-file flags
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "repl", "--eval-file", "./a.ts", "--eval-file", "./b.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: Some(vec!["./a.ts".to_string(), "./b.ts".to_string()]),
        eval: None,
        is_default_command: false,
        json: false,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn allow_read_allowlist() {
  #[allow(
    clippy::disallowed_methods,
    reason = "only building an argv string; no fs access"
  )]
  let temp_dir = std::env::temp_dir().to_string_lossy().into_owned();

  let r = flags_from_vec(svec![
    "ende",
    "run",
    format!("--allow-read=.,{}", temp_dir),
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      permissions: PermissionFlags {
        allow_read: Some(vec![String::from("."), temp_dir]),
        ..Default::default()
      },
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_read_denylist() {
  #[allow(
    clippy::disallowed_methods,
    reason = "only building an argv string; no fs access"
  )]
  let temp_dir = std::env::temp_dir().to_string_lossy().into_owned();

  let r = flags_from_vec(svec![
    "ende",
    "run",
    format!("--deny-read=.,{}", temp_dir),
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      permissions: PermissionFlags {
        deny_read: Some(vec![String::from("."), temp_dir]),
        ..Default::default()
      },
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn ignore_read_ignorelist() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--ignore-read=something.txt",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        ignore_read: Some(svec!["something.txt"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn ignore_read_ignorelist_multiple() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--ignore-read=something.txt",
    "--ignore-read=something2.txt",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        ignore_read: Some(svec!["something.txt", "something2.txt"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn ignore_read_ignorelist_comma_separated() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--ignore-read=something.txt,something2.txt",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        ignore_read: Some(svec!["something.txt", "something2.txt"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_write_allowlist() {
  #[allow(
    clippy::disallowed_methods,
    reason = "only building an argv string; no fs access"
  )]
  let temp_dir = std::env::temp_dir().to_string_lossy().into_owned();

  let r = flags_from_vec(svec![
    "ende",
    "run",
    format!("--allow-write=.,{}", temp_dir),
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      permissions: PermissionFlags {
        allow_write: Some(vec![String::from("."), temp_dir]),
        ..Default::default()
      },
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_write_denylist() {
  #[allow(
    clippy::disallowed_methods,
    reason = "only building an argv string; no fs access"
  )]
  let temp_dir = std::env::temp_dir().to_string_lossy().into_owned();

  let r = flags_from_vec(svec![
    "ende",
    "run",
    format!("--deny-write=.,{}", temp_dir),
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      permissions: PermissionFlags {
        deny_write: Some(vec![String::from("."), temp_dir]),
        ..Default::default()
      },
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_net_allowlist() {
  let r =
    flags_from_vec(svec!["ende", "run", "--allow-net=127.0.0.1", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_net: Some(svec!["127.0.0.1"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_net_denylist() {
  let r = flags_from_vec(svec!["ende", "--deny-net=127.0.0.1", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      permissions: PermissionFlags {
        deny_net: Some(svec!["127.0.0.1"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_env_allowlist() {
  let r = flags_from_vec(svec!["ende", "run", "--allow-env=HOME", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_env: Some(svec!["HOME"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_env_denylist() {
  let r = flags_from_vec(svec!["ende", "run", "--deny-env=HOME", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        deny_env: Some(svec!["HOME"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn ignore_env_ignorelist() {
  let r =
    flags_from_vec(svec!["ende", "run", "--ignore-env=HOME", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        ignore_env: Some(svec!["HOME"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_env_allowlist_multiple() {
  let r =
    flags_from_vec(svec!["ende", "run", "--allow-env=HOME,PATH", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_env: Some(svec!["HOME", "PATH"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_env_denylist_multiple() {
  let r =
    flags_from_vec(svec!["ende", "run", "--deny-env=HOME,PATH", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        deny_env: Some(svec!["HOME", "PATH"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_env_ignorelist_multiple() {
  let r =
    flags_from_vec(svec!["ende", "run", "--ignore-env=HOME,PATH", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        ignore_env: Some(svec!["HOME", "PATH"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_env_allowlist_validator() {
  let r = flags_from_vec(svec!["ende", "run", "--allow-env=HOME", "script.ts"]);
  assert!(r.is_ok());
  let r = flags_from_vec(svec!["ende", "--allow-env=H=ME", "script.ts"]);
  assert!(r.is_err());
  let r =
    flags_from_vec(svec!["ende", "run", "--allow-env=H\0ME", "script.ts"]);
  assert!(r.is_err());
}

#[test]
fn deny_env_denylist_validator() {
  let r = flags_from_vec(svec!["ende", "run", "--deny-env=HOME", "script.ts"]);
  assert!(r.is_ok());
  let r = flags_from_vec(svec!["ende", "run", "--deny-env=H=ME", "script.ts"]);
  assert!(r.is_err());
  let r = flags_from_vec(svec!["ende", "--deny-env=H\0ME", "script.ts"]);
  assert!(r.is_err());
}

#[test]
fn allow_sys() {
  let r = flags_from_vec(svec!["ende", "run", "--allow-sys", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_sys: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_sys() {
  let r = flags_from_vec(svec!["ende", "run", "--deny-sys", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        deny_sys: Some(vec![]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_sys_allowlist() {
  let r =
    flags_from_vec(svec!["ende", "run", "--allow-sys=hostname", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_sys: Some(svec!["hostname"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_sys_denylist() {
  let r = flags_from_vec(svec!["ende", "--deny-sys=hostname", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      permissions: PermissionFlags {
        deny_sys: Some(svec!["hostname"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_sys_allowlist_multiple() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-sys=hostname,osRelease",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_sys: Some(svec!["hostname", "osRelease"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_sys_denylist_multiple() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--deny-sys=hostname,osRelease",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        deny_sys: Some(svec!["hostname", "osRelease"]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_sys_allowlist_validator() {
  let r =
    flags_from_vec(svec!["ende", "run", "--allow-sys=hostname", "script.ts"]);
  assert!(r.is_ok());
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-sys=hostname,osRelease",
    "script.ts"
  ]);
  assert!(r.is_ok());
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-sys=inspector,setuid,umask,username",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap().permissions.allow_sys,
    Some(svec!["inspector", "setuid", "umask", "username"])
  );
  let r = flags_from_vec(svec!["ende", "run", "--allow-sys=foo", "script.ts"]);
  assert_eq!(r.unwrap_err().message, "unknown sys descriptor: 'foo'");
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-sys=hostname,foo",
    "script.ts"
  ]);
  assert_eq!(r.unwrap_err().message, "unknown sys descriptor: 'foo'");
}

#[test]
fn deny_sys_denylist_validator() {
  let r =
    flags_from_vec(svec!["ende", "run", "--deny-sys=hostname", "script.ts"]);
  assert!(r.is_ok());
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--deny-sys=hostname,osRelease",
    "script.ts"
  ]);
  assert!(r.is_ok());
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--deny-sys=inspector,setuid,umask,username",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap().permissions.deny_sys,
    Some(svec!["inspector", "setuid", "umask", "username"])
  );
  let r = flags_from_vec(svec!["ende", "run", "--deny-sys=foo", "script.ts"]);
  assert_eq!(r.unwrap_err().message, "unknown sys descriptor: 'foo'");
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--deny-sys=hostname,foo",
    "script.ts"
  ]);
  assert_eq!(r.unwrap_err().message, "unknown sys descriptor: 'foo'");
}

#[test]
fn reload_validator() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--reload=http://deno.land/",
    "script.ts"
  ]);
  assert!(r.is_ok(), "should accept valid urls");

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--reload=http://deno.land/a,http://deno.land/b",
    "script.ts"
  ]);
  assert!(r.is_ok(), "should accept accept multiple valid urls");

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--reload=./relativeurl/",
    "script.ts"
  ]);
  assert!(r.is_err(), "Should reject relative urls that start with ./");

  let r =
    flags_from_vec(svec!["ende", "run", "--reload=relativeurl/", "script.ts"]);
  assert!(r.is_err(), "Should reject relative urls");

  let r =
    flags_from_vec(svec!["ende", "run", "--reload=/absolute", "script.ts"]);
  assert!(r.is_err(), "Should reject absolute urls");

  let r = flags_from_vec(svec!["ende", "--reload=/", "script.ts"]);
  assert!(r.is_err(), "Should reject absolute root url");

  let r = flags_from_vec(svec!["ende", "run", "--reload=", "script.ts"]);
  assert!(r.is_err(), "Should reject when nothing is provided");

  let r = flags_from_vec(svec!["ende", "run", "--reload=,", "script.ts"]);
  assert!(r.is_err(), "Should reject when a single comma is provided");

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--reload=,http://deno.land/a",
    "script.ts"
  ]);
  assert!(r.is_err(), "Should reject a leading comma");

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--reload=http://deno.land/a,",
    "script.ts"
  ]);
  assert!(r.is_err(), "Should reject a trailing comma");
}

#[test]
fn run_import_map() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--import-map=import_map.json",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      import_map_path: Some("import_map.json".to_owned()),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn info_import_map() {
  let r = flags_from_vec(svec![
    "ende",
    "info",
    "--import-map=import_map.json",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        file: Some("script.ts".to_string()),
        json: false,
      }),
      import_map_path: Some("import_map.json".to_owned()),
      ..Flags::default()
    }
  );
}

#[test]
fn cache_import_map() {
  let r = flags_from_vec(svec![
    "ende",
    "cache",
    "--import-map=import_map.json",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Cache(CacheFlags {
        files: svec!["script.ts"],
      }),
      import_map_path: Some("import_map.json".to_owned()),
      ..Flags::default()
    }
  );
}

#[test]
fn doc_import_map() {
  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "--import-map=import_map.json",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        source_files: DocSourceFileFlag::Paths(vec!["script.ts".to_owned()]),
        private: false,
        json: false,
        html: None,
        lint: false,
        filter: None,
      }),
      import_map_path: Some("import_map.json".to_owned()),
      ..Flags::default()
    }
  );
}

#[test]
fn doc_compile_args() {
  let flags = flags_from_vec(svec![
    "ende",
    "doc",
    "--config=ende.jsonc",
    "--vendor",
    "--cert=example.crt",
    "--unsafely-ignore-certificate-errors=example.com",
    "script.ts"
  ])
  .unwrap();
  assert_eq!(flags.config_flag, ConfigFlag::Path("ende.jsonc".to_owned()));
  assert_eq!(flags.vendor, Some(true));
  assert_eq!(flags.ca_data, Some(CaData::File("example.crt".to_owned())));
  assert_eq!(
    flags.unsafely_ignore_certificate_errors,
    Some(vec!["example.com".to_owned()])
  );

  let flags =
    flags_from_vec(svec!["ende", "doc", "--no-config", "script.ts"]).unwrap();
  assert_eq!(flags.config_flag, ConfigFlag::Disabled);
}

#[test]
fn doc_minimum_dependency_age() {
  for flag in ["--minimum-dependency-age=0", "--min-dep-age=0"] {
    let flags =
      flags_from_vec(svec!["ende", "doc", flag, "script.ts"]).unwrap();
    assert_eq!(
      flags.minimum_dependency_age,
      Some(NewestDependencyDate::Disabled)
    );
  }
}

#[test]
fn run_env_default() {
  let r = flags_from_vec(svec!["ende", "run", "--env", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      env_file: Some(vec![".env".to_owned()]),
      env_file_default: true,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_env_file_default() {
  let r = flags_from_vec(svec!["ende", "run", "--env-file", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      env_file: Some(vec![".env".to_owned()]),
      env_file_default: true,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_no_code_cache() {
  let r = flags_from_vec(svec!["ende", "--no-code-cache", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn run_env_defined() {
  let r =
    flags_from_vec(svec!["ende", "run", "--env=.another_env", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      env_file: Some(vec![".another_env".to_owned()]),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_env_file_defined() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--env-file=.another_env",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      env_file: Some(vec![".another_env".to_owned()]),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_multiple_env_file_defined() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--env-file",
    "--env-file=.two_env",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      env_file: Some(vec![".env".to_owned(), ".two_env".to_owned()]),
      env_file_default: true,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

// The dependency and registry subcommands also accept --env-file so that
// registry credentials kept in a .env file can be loaded before the command
// resolves a dependency graph or talks to a registry.
#[test]
fn dep_and_registry_subcommands_env_file() {
  // (args, expected env_file) pairs, one per supported subcommand.
  let cases: Vec<(Vec<String>, Vec<String>)> = vec![
    (
      svec!["ende", "add", "--env-file", "@david/which"],
      svec![".env"],
    ),
    (svec!["ende", "why", "--env-file", "express"], svec![".env"]),
    (svec!["ende", "outdated", "--env-file"], svec![".env"]),
    (svec!["ende", "update", "--env-file"], svec![".env"]),
    (
      svec!["ende", "check", "--env-file", "main.ts"],
      svec![".env"],
    ),
    (svec!["ende", "doc", "--env-file", "main.ts"], svec![".env"]),
    (
      svec!["ende", "info", "--env-file", "main.ts"],
      svec![".env"],
    ),
    (svec!["ende", "ci", "--env-file"], svec![".env"]),
    (svec!["ende", "publish", "--env-file"], svec![".env"]),
  ];
  for (args, expected) in cases {
    let flags = flags_from_vec(args.clone())
      .unwrap_or_else(|e| panic!("failed to parse {args:?}: {e}"));
    assert_eq!(
      flags.env_file,
      Some(expected),
      "unexpected env_file for {args:?}",
    );
  }
}

#[test]
fn dep_and_registry_subcommands_env_file_explicit_and_multiple() {
  // An explicit path is honored.
  let flags =
    flags_from_vec(svec!["ende", "check", "--env-file=.prod.env", "main.ts"])
      .unwrap();
  assert_eq!(flags.env_file, Some(svec![".prod.env"]));

  // The --env alias works the same as --env-file.
  let flags =
    flags_from_vec(svec!["ende", "outdated", "--env=.prod.env"]).unwrap();
  assert_eq!(flags.env_file, Some(svec![".prod.env"]));

  // Multiple --env-file flags accumulate in order.
  let flags = flags_from_vec(svec![
    "ende",
    "publish",
    "--env-file",
    "--env-file=.prod.env"
  ])
  .unwrap();
  assert_eq!(
    flags.env_file,
    Some(svec![".env".to_owned(), ".prod.env".to_owned()])
  );
}

#[test]
fn cache_multiple() {
  let r = flags_from_vec(svec!["ende", "cache", "script.ts", "script_two.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Cache(CacheFlags {
        files: svec!["script.ts", "script_two.ts"],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn run_seed() {
  let r = flags_from_vec(svec!["ende", "run", "--seed", "250", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      seed: Some(250_u64),
      v8_flags: svec!["--random-seed=250"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_seed_with_v8_flags() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--seed",
    "250",
    "--v8-flags=--expose-gc",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      seed: Some(250_u64),
      v8_flags: svec!["--expose-gc", "--random-seed=250"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn install() {
  let r = flags_from_vec(svec![
    "ende",
    "install",
    "-g",
    "jsr:@std/http/file-server",
    "npm:chalk",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Install(InstallFlags::Global(
        InstallFlagsGlobal {
          name: None,
          module_urls: svec!["jsr:@std/http/file-server", "npm:chalk"],
          args: vec![],
          root: None,
          force: false,
          compile: false,
        }
      ),),
      ..Flags::default()
    }
  );

  let r =
    flags_from_vec(svec!["ende", "install", "-g", "jsr:@std/http/file-server"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Install(InstallFlags::Global(
        InstallFlagsGlobal {
          name: None,
          module_urls: svec!["jsr:@std/http/file-server"],
          args: vec![],
          root: None,
          force: false,
          compile: false,
        }
      ),),
      ..Flags::default()
    }
  );
}

#[test]
fn install_with_flags() {
  // (Ende only.) `--lock` takes its path after `=`.
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "install", "--global", "--import-map", "import_map.json", "--no-remote", "--config", "tsconfig.json", "--no-check", "--unsafely-ignore-certificate-errors", "--reload", "--lock=lock.json", "--cert", "example.crt", "--cached-only", "--allow-read", "--allow-net", "--v8-flags=--help", "--seed", "1", "--inspect=127.0.0.1:9229", "--name", "file_server", "--root", "/foo", "--force", "--env=.example.env", "jsr:@std/http/file-server", "--", "foo", "bar"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Install(InstallFlags::Global(
        InstallFlagsGlobal {
          name: Some("file_server".to_string()),
          module_urls: svec!["jsr:@std/http/file-server"],
          args: svec!["foo", "bar"],
          root: Some("/foo".to_string()),
          force: true,
          compile: false,
        }
      ),),
      import_map_path: Some("import_map.json".to_string()),
      no_remote: true,
      config_flag: ConfigFlag::Path("tsconfig.json".to_owned()),
      type_check_mode: TypeCheckMode::None,
      reload: true,
      lock: Some(String::from("lock.json")),
      ca_data: Some(CaData::File("example.crt".to_string())),
      cached_only: true,
      v8_flags: svec!["--help", "--random-seed=1"],
      seed: Some(1),
      inspect: Some("127.0.0.1:9229".parse().unwrap()),
      unsafely_ignore_certificate_errors: Some(vec![]),
      permissions: PermissionFlags {
        allow_net: Some(vec![]),
        allow_read: Some(vec![]),
        ..Default::default()
      },
      env_file: Some(vec![".example.env".to_owned()]),
      ..Flags::default()
    }
  );
}

#[test]
fn uninstall() {
  let r = flags_from_vec(svec!["ende", "uninstall"]);
  assert!(r.is_err(),);

  let r = flags_from_vec(svec![
    "ende",
    "uninstall",
    "--frozen",
    "--lockfile-only",
    "@std/load"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Uninstall(UninstallFlags {
        kind: UninstallKind::Local(RemoveFlags {
          packages: vec!["@std/load".to_string()],
          lockfile_only: true,
        }),
      }),
      frozen_lockfile: Some(true),
      ..Flags::default()
    }
  );

  let r =
    flags_from_vec(svec!["ende", "uninstall", "file_server", "@std/load"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Uninstall(UninstallFlags {
        kind: UninstallKind::Local(RemoveFlags {
          packages: vec!["file_server".to_string(), "@std/load".to_string()],
          lockfile_only: false,
        }),
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "uninstall", "-g", "file_server"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Uninstall(UninstallFlags {
        kind: UninstallKind::Global(UninstallFlagsGlobal {
          packages: svec!["file_server"],
          root: None,
        }),
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "uninstall",
    "-g",
    "--root",
    "/user/foo/bar",
    "file_server"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Uninstall(UninstallFlags {
        kind: UninstallKind::Global(UninstallFlagsGlobal {
          packages: svec!["file_server"],
          root: Some("/user/foo/bar".to_string()),
        }),
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "uninstall",
    "-g",
    "--root",
    "/user/foo/bar",
    "cowsay",
    "file_server"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Uninstall(UninstallFlags {
        kind: UninstallKind::Global(UninstallFlagsGlobal {
          packages: svec!["cowsay", "file_server"],
          root: Some("/user/foo/bar".to_string()),
        }),
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn uninstall_with_help_flag() {
  let r = flags_from_vec(svec!["ende", "uninstall", "--help"]);
  assert!(r.is_ok());
}

#[test]
fn log_level() {
  let r =
    flags_from_vec(svec!["ende", "run", "--log-level=debug", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      log_level: Some(Level::Debug),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

// (Ende only.)
#[test]
fn http_timeout() {
  let r = flags_from_vec(svec!["ende", "run", "--http-timeout=5", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      http_timeout: Some(5),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
  // A global flag: also before the subcommand, and with a space.
  let r = flags_from_vec(svec![
    "ende",
    "--http-timeout",
    "0",
    "add",
    "jsr:@std/path"
  ]);
  assert_eq!(r.unwrap().http_timeout, Some(0));
  // After the script it belongs to the script.
  let r = flags_from_vec(svec!["ende", "run", "script.ts", "--http-timeout=5"]);
  assert_eq!(r.unwrap().http_timeout, None);
  let r = flags_from_vec(svec!["ende", "run", "--http-timeout=soon", "a.ts"]);
  assert!(r.is_err());
}

#[test]
fn quiet() {
  let r = flags_from_vec(svec!["ende", "-q", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      log_level: Some(Level::Error),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn completions() {
  let r = flags_from_vec(svec!["ende", "completions", "zsh"]).unwrap();

  match r.subcommand {
    EndeSubcommand::Completions(CompletionsFlags::Static(buf)) => {
      assert!(!buf.is_empty())
    }
    _ => unreachable!(),
  }
}

#[test]
fn run_with_args() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "script.ts",
    "--allow-read",
    "--allow-net"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      argv: svec!["--allow-read", "--allow-net"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--location",
    "https:foo",
    "--allow-read",
    "script.ts",
    "--allow-net",
    "-r",
    "--help",
    "--foo",
    "bar"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      location: Some(Url::parse("https://foo/").unwrap()),
      permissions: PermissionFlags {
        allow_read: Some(vec![]),
        ..Default::default()
      },
      argv: svec!["--allow-net", "-r", "--help", "--foo", "bar"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "run", "script.ts", "foo", "bar"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      argv: svec!["foo", "bar"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
  let r = flags_from_vec(svec!["ende", "run", "script.ts", "-"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      argv: svec!["-"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "run", "script.ts", "-", "foo", "bar"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      argv: svec!["-", "foo", "bar"],
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn no_check() {
  let r = flags_from_vec(svec!["ende", "--no-check", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      type_check_mode: TypeCheckMode::None,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn no_check_remote() {
  let r =
    flags_from_vec(svec!["ende", "run", "--no-check=remote", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn repl_with_unsafely_ignore_certificate_errors() {
  let r = flags_from_vec(svec![
    "ende",
    "repl",
    "--eval",
    "console.log('hello');",
    "--unsafely-ignore-certificate-errors"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: None,
        eval: Some("console.log('hello');".to_string()),
        is_default_command: false,
        json: false,
      }),
      unsafely_ignore_certificate_errors: Some(vec![]),
      type_check_mode: TypeCheckMode::None,
      ..Flags::default()
    }
  );
}

#[test]
fn run_with_unsafely_ignore_certificate_errors() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--unsafely-ignore-certificate-errors",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      unsafely_ignore_certificate_errors: Some(vec![]),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_with_unsafely_treat_insecure_origin_as_secure_with_ipv6_address() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--unsafely-ignore-certificate-errors=deno.land,localhost,[::],127.0.0.1,[::1],1.2.3.4",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      unsafely_ignore_certificate_errors: Some(svec![
        "deno.land",
        "localhost",
        "[::]",
        "127.0.0.1",
        "[::1]",
        "1.2.3.4"
      ]),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn repl_with_unsafely_treat_insecure_origin_as_secure_with_ipv6_address() {
  let r = flags_from_vec(svec![
    "ende",
    "repl",
    "--unsafely-ignore-certificate-errors=deno.land,localhost,[::],127.0.0.1,[::1],1.2.3.4"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: None,
        eval: None,
        is_default_command: false,
        json: false,
      }),
      unsafely_ignore_certificate_errors: Some(svec![
        "deno.land",
        "localhost",
        "[::]",
        "127.0.0.1",
        "[::1]",
        "1.2.3.4"
      ]),
      type_check_mode: TypeCheckMode::None,
      ..Flags::default()
    }
  );
}

#[test]
fn no_remote() {
  let r = flags_from_vec(svec!["ende", "run", "--no-remote", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      no_remote: true,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn vendor_flag() {
  let r = flags_from_vec(svec!["ende", "run", "--vendor", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      vendor: Some(true),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "run", "--vendor=false", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      vendor: Some(false),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn cached_only() {
  let r = flags_from_vec(svec!["ende", "run", "--cached-only", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      cached_only: true,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_net_allowlist_with_ports() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-net=deno.land,:8000,:4545",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_net: Some(svec![
          "deno.land",
          "0.0.0.0:8000",
          "127.0.0.1:8000",
          "localhost:8000",
          "0.0.0.0:4545",
          "127.0.0.1:4545",
          "localhost:4545"
        ]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_net_denylist_with_ports() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--deny-net=deno.land,:8000,:4545",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        deny_net: Some(svec![
          "deno.land",
          "0.0.0.0:8000",
          "127.0.0.1:8000",
          "localhost:8000",
          "0.0.0.0:4545",
          "127.0.0.1:4545",
          "localhost:4545"
        ]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn allow_net_allowlist_with_ipv6_address() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-net=deno.land,deno.land:80,[::],127.0.0.1,[::1],1.2.3.4:5678,:5678,[::1]:8080",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        allow_net: Some(svec![
          "deno.land",
          "deno.land:80",
          "[::]",
          "127.0.0.1",
          "[::1]",
          "1.2.3.4:5678",
          "0.0.0.0:5678",
          "127.0.0.1:5678",
          "localhost:5678",
          "[::1]:8080"
        ]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn deny_net_denylist_with_ipv6_address() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--deny-net=deno.land,deno.land:80,[::],127.0.0.1,[::1],1.2.3.4:5678,:5678,[::1]:8080",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      permissions: PermissionFlags {
        deny_net: Some(svec![
          "deno.land",
          "deno.land:80",
          "[::]",
          "127.0.0.1",
          "[::1]",
          "1.2.3.4:5678",
          "0.0.0.0:5678",
          "127.0.0.1:5678",
          "localhost:5678",
          "[::1]:8080"
        ]),
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

// PORT-SKIP: no_colon_in_value_name walks the whole CommandDef tree; kept in cli/args/flags.rs

#[test]
fn test_with_flags() {
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "test", "--no-remote", "--trace-leaks", "--no-run", "--filter", "- foo", "--coverage=cov", "--clean", "--location", "https:foo", "--allow-net", "--permit-no-files", "dir1/", "dir2/", "--", "arg1", "arg2"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: true,
        doc: false,
        fail_fast: None,
        filter: Some("- foo".to_string()),
        permit_no_files: true,
        files: FileFlags {
          include: vec!["dir1/".to_string(), "dir2/".to_string()],
          ignore: vec![],
        },
        shuffle: None,
        retry: 0,
        repeats: 0,
        shard: None,
        parallel: false,
        trace_leaks: true,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: Some("cov".to_string()),
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: true,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      no_remote: true,
      location: Some(Url::parse("https://foo/").unwrap()),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        allow_net: Some(vec![]),
        ..Default::default()
      },
      argv: svec!["arg1", "arg2"],
      ..Flags::default()
    }
  );
}

#[test]
fn run_with_cafile() {
  let r =
    flags_from_vec(svec!["ende", "run", "--cert", "example.crt", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      ca_data: Some(CaData::File("example.crt".to_owned())),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_with_base64_cafile() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--cert",
    "base64:bWVvdw==",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      ca_data: Some(CaData::Bytes(b"meow".into())),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn run_with_enable_testing_features() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--enable-testing-features-do-not-use",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      enable_testing_features: true,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn test_with_fail_fast() {
  let r = flags_from_vec(svec!["ende", "test", "--fail-fast=3"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: false,
        doc: false,
        fail_fast: Some(NonZeroUsize::new(3).unwrap()),
        filter: None,
        permit_no_files: false,
        shuffle: None,
        retry: 0,
        repeats: 0,
        shard: None,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        parallel: false,
        trace_leaks: false,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: None,
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: false,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "test", "--fail-fast=0"]);
  assert!(r.is_err());
}

#[test]
fn test_with_enable_testing_features() {
  let r = flags_from_vec(svec![
    "ende",
    "test",
    "--enable-testing-features-do-not-use"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: false,
        doc: false,
        fail_fast: None,
        filter: None,
        permit_no_files: false,
        shuffle: None,
        retry: 0,
        repeats: 0,
        shard: None,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        parallel: false,
        trace_leaks: false,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: None,
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: false,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      enable_testing_features: true,
      ..Flags::default()
    }
  );
}

#[test]
fn test_changed() {
  let r = flags_from_vec(svec!["ende", "test", "--changed"]);
  assert_eq!(
    r.unwrap().subcommand,
    EndeSubcommand::Test(TestFlags {
      changed: Some(None),
      ..Default::default()
    })
  );

  let r = flags_from_vec(svec!["ende", "test", "--changed=origin/main"]);
  assert_eq!(
    r.unwrap().subcommand,
    EndeSubcommand::Test(TestFlags {
      changed: Some(Some("origin/main".to_string())),
      ..Default::default()
    })
  );

  // space-separated value is not allowed (would be ambiguous with file args)
  let r = flags_from_vec(svec!["ende", "test", "--changed", "HEAD~1"]);
  assert_eq!(
    r.unwrap().subcommand,
    EndeSubcommand::Test(TestFlags {
      changed: Some(None),
      files: FileFlags {
        include: vec!["HEAD~1".to_string()],
        ignore: vec![],
      },
      ..Default::default()
    })
  );
}

#[test]
fn test_related() {
  let r = flags_from_vec(svec!["ende", "test", "--related=src/a.ts,src/b.ts"]);
  assert_eq!(
    r.unwrap().subcommand,
    EndeSubcommand::Test(TestFlags {
      related: svec!["src/a.ts", "src/b.ts"],
      ..Default::default()
    })
  );
}

#[test]
fn test_changed_conflicts_with_watch() {
  let r = flags_from_vec(svec!["ende", "test", "--changed", "--watch"]);
  assert!(r.is_err());
  let r = flags_from_vec(svec!["ende", "test", "--related=a.ts", "--watch"]);
  assert!(r.is_err());
}

#[test]
fn test_reporter() {
  let r = flags_from_vec(svec!["ende", "test", "--reporter=pretty"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        reporter: TestReporterConfig::Pretty,
        ..Default::default()
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "test", "--reporter=dot"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        reporter: TestReporterConfig::Dot,
        ..Default::default()
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      log_level: Some(Level::Error),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "test", "--reporter=junit"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        reporter: TestReporterConfig::Junit,
        ..Default::default()
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "test", "--reporter=tap"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        reporter: TestReporterConfig::Tap,
        ..Default::default()
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      log_level: Some(Level::Error),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "test",
    "--reporter=dot",
    "--junit-path=report.xml"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        reporter: TestReporterConfig::Dot,
        junit_path: Some("report.xml".to_string()),
        ..Default::default()
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      log_level: Some(Level::Error),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "test", "--junit-path"]);
  assert!(r.is_err());
}

#[test]
fn test_shuffle() {
  let r = flags_from_vec(svec!["ende", "test", "--shuffle=1"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: false,
        doc: false,
        fail_fast: None,
        filter: None,
        permit_no_files: false,
        shuffle: Some(1),
        retry: 0,
        repeats: 0,
        shard: None,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        parallel: false,
        trace_leaks: false,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: None,
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: false,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );
}

#[test]
fn test_retry_and_repeats() {
  let r = flags_from_vec(svec!["ende", "test", "--retry=3", "--repeats=2"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: false,
        doc: false,
        fail_fast: None,
        filter: None,
        permit_no_files: false,
        shuffle: None,
        retry: 3,
        repeats: 2,
        shard: None,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        parallel: false,
        trace_leaks: false,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: None,
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: false,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );
}

#[test]
fn test_shard() {
  let r = flags_from_vec(svec!["ende", "test", "--shard=2/3"]);
  let flags = r.unwrap();
  assert!(matches!(
    flags.subcommand,
    EndeSubcommand::Test(TestFlags {
      shard: Some((2, 3)),
      ..
    })
  ));

  // Invalid shard values are rejected at parse time.
  assert!(flags_from_vec(svec!["ende", "test", "--shard=3/2"]).is_err());
  assert!(flags_from_vec(svec!["ende", "test", "--shard=0/2"]).is_err());
  assert!(flags_from_vec(svec!["ende", "test", "--shard=1/0"]).is_err());
  assert!(flags_from_vec(svec!["ende", "test", "--shard=foo"]).is_err());
}

#[test]
fn test_watch() {
  let r = flags_from_vec(svec!["ende", "test", "--watch"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: false,
        doc: false,
        fail_fast: None,
        filter: None,
        permit_no_files: false,
        shuffle: None,
        retry: 0,
        repeats: 0,
        shard: None,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        parallel: false,
        trace_leaks: false,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: None,
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: false,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      watch: Some(Default::default()),
      ..Flags::default()
    }
  );
}
#[test]
fn test_watch_explicit_cwd() {
  let r = flags_from_vec(svec!["ende", "test", "--watch", "./"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: false,
        doc: false,
        fail_fast: None,
        filter: None,
        permit_no_files: false,
        shuffle: None,
        retry: 0,
        repeats: 0,
        shard: None,
        files: FileFlags {
          include: vec!["./".to_string()],
          ignore: vec![],
        },
        parallel: false,
        trace_leaks: false,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: None,
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: false,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      watch: Some(Default::default()),
      ..Flags::default()
    }
  );
}

#[test]
fn test_watch_with_no_clear_screen() {
  let r = flags_from_vec(svec!["ende", "test", "--watch", "--no-clear-screen"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        no_run: false,
        doc: false,
        fail_fast: None,
        filter: None,
        permit_no_files: false,
        shuffle: None,
        retry: 0,
        repeats: 0,
        shard: None,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        parallel: false,
        trace_leaks: false,
        sanitize_ops: false,
        sanitize_resources: false,
        coverage_dir: None,
        coverage_raw_data_only: false,
        coverage_threshold: None,
        clean: false,
        reporter: Default::default(),
        junit_path: None,
        hide_stacktraces: false,
        changed: None,
        related: vec![],
        update_snapshots: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        no_clear_screen: true,
        exclude: vec![],
        paths: vec![],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn test_watch_with_paths() {
  let r = flags_from_vec(svec!("ende", "test", "--watch=foo"));

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("foo")],
        no_clear_screen: false,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "test", "--watch=foo,bar"]);

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("foo"), String::from("bar")],
        no_clear_screen: false,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn test_watch_with_excluded_paths() {
  let r =
    flags_from_vec(svec!("ende", "test", "--watch", "--watch-exclude=foo",));

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![],
        no_clear_screen: false,
        exclude: vec![String::from("foo")],
      }),
      ..Flags::default()
    }
  );

  let r =
    flags_from_vec(
      svec!("ende", "test", "--watch=foo", "--watch-exclude=bar",),
    );
  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("foo")],
        no_clear_screen: false,
        exclude: vec![String::from("bar")],
      }),
      ..Flags::default()
    }
  );

  let r =
    flags_from_vec(
      svec!["ende", "test", "--watch", "--watch-exclude=foo,bar",],
    );

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![],
        no_clear_screen: false,
        exclude: vec![String::from("foo"), String::from("bar")],
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "test",
    "--watch=foo,bar",
    "--watch-exclude=baz,qux",
  ]);

  let flags = r.unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("foo"), String::from("bar")],
        no_clear_screen: false,
        exclude: vec![String::from("baz"), String::from("qux"),],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn test_coverage_default_dir() {
  let r = flags_from_vec(svec!["ende", "test", "--coverage"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        coverage_dir: Some("coverage".to_string()),
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn test_hide_stacktraces() {
  let r = flags_from_vec(svec!["ende", "test", "--hide-stacktraces"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags {
        hide_stacktraces: true,
        update_snapshots: false,
        ..TestFlags::default()
      }),
      type_check_mode: TypeCheckMode::Local,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn upgrade_with_ca_file() {
  let r = flags_from_vec(svec!["ende", "upgrade", "--cert", "example.crt"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
        force: false,
        dry_run: false,
        no_delta: false,
        version: None,
        output: None,
        checksum: None,
        pr: None,
        branch: None,
      }),
      ca_data: Some(CaData::File("example.crt".to_owned())),
      ..Flags::default()
    }
  );
}

#[test]
fn upgrade_with_unsafely_ignore_certificate_errors() {
  // The value must be attached with `=`, so a bare flag doesn't consume the
  // version positional that follows it.
  let cases = [
    ("--unsafely-ignore-certificate-errors", svec![]),
    (
      "--unsafely-ignore-certificate-errors=ende.sh,localhost",
      svec!["ende.sh", "localhost"],
    ),
  ];
  for (flag, expected) in cases {
    let flags =
      flags_from_vec(svec!["ende", "upgrade", flag, "2026.10.14"]).unwrap();
    let EndeSubcommand::Upgrade(u) = &flags.subcommand else {
      unreachable!()
    };
    assert_eq!(u.version.as_deref(), Some("2026.10.14"), "{flag}");
    assert_eq!(
      flags.unsafely_ignore_certificate_errors,
      Some(expected),
      "{flag}"
    );
  }
}

#[test]
fn upgrade_version() {
  for args in [
    svec!["ende", "upgrade", "2026.10.14.1"],
    svec!["ende", "upgrade", "--version", "2026.10.14.1"],
    // the positional version takes precedence over `--version`
    svec!["ende", "upgrade", "--version", "2026.10.14", "2026.10.14.1"],
  ] {
    assert_eq!(
      flags_from_vec(args.clone()).unwrap(),
      Flags {
        subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
          force: false,
          dry_run: false,
          no_delta: false,
          version: Some("2026.10.14.1".to_string()),
          output: None,
          checksum: None,
          pr: None,
          branch: None,
        }),
        ..Flags::default()
      },
      "{args:?}"
    );
  }
}

#[test]
fn upgrade_channel_flags_removed() {
  for flag in ["--canary", "--rc", "--release-candidate", "--lts"] {
    let err = flags_from_vec(svec!["ende", "upgrade", flag]).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::UnknownFlag, "{flag}");
    assert_eq!(err.message, format!("unexpected argument '{flag}' found"));
    assert_eq!(
      err.suggestion,
      Some(format!("`{flag}` is not supported in Ende")),
      "{flag}"
    );
  }
}

#[test]
fn upgrade_channel_names_rejected() {
  for channel in ["canary", "rc", "lts", "alpha", "beta", "stable", "Canary"] {
    for args in [
      svec!["ende", "upgrade", channel],
      svec!["ende", "upgrade", "--version", channel],
    ] {
      let err = flags_from_vec(args.clone()).unwrap_err();
      assert_eq!(err.kind, CliErrorKind::InvalidValue, "{args:?}");
      assert_eq!(
        err.message,
        format!(
          "Ende has a single release channel; `{channel}` is not supported"
        ),
        "{args:?}"
      );
      assert_eq!(
        err.suggestion.as_deref(),
        Some("run `ende upgrade` to install the latest release"),
        "{args:?}"
      );
    }
  }
}

#[test]
fn upgrade_commit_hash_rejected() {
  let hash = "9bc2dd29ad6ba334fd57a20114e367d3c04763d4";
  let err = flags_from_vec(svec!["ende", "upgrade", hash]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::InvalidValue);
  assert_eq!(
    err.message,
    format!(
      "Ende has a single release channel; installing a commit hash (`{hash}`) is not supported"
    )
  );
}

#[test]
fn upgrade_pr() {
  let r = flags_from_vec(svec!["ende", "upgrade", "pr", "12345"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
        force: false,
        dry_run: false,
        no_delta: false,
        version: None,
        output: None,
        checksum: None,
        pr: Some(12345),
        branch: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn upgrade_pr_with_hash_prefix() {
  let r = flags_from_vec(svec!["ende", "upgrade", "pr", "#6789"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
        force: false,
        dry_run: false,
        no_delta: false,
        version: None,
        output: None,
        checksum: None,
        pr: Some(6789),
        branch: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn upgrade_pr_with_flags() {
  let r = flags_from_vec(svec!["ende", "upgrade", "--dry-run", "pr", "33250"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
        force: false,
        dry_run: true,
        no_delta: false,
        version: None,
        output: None,
        checksum: None,
        pr: Some(33250),
        branch: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn upgrade_pr_missing_number() {
  let r = flags_from_vec(svec!["ende", "upgrade", "pr"]);
  assert!(r.is_err());
}

#[test]
fn upgrade_pr_invalid_number() {
  let r = flags_from_vec(svec!["ende", "upgrade", "pr", "abc"]);
  assert!(r.is_err());
}

#[test]
fn cache_with_cafile() {
  let r = flags_from_vec(svec![
    "ende",
    "cache",
    "--cert",
    "example.crt",
    "script.ts",
    "script_two.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Cache(CacheFlags {
        files: svec!["script.ts", "script_two.ts"],
      }),
      ca_data: Some(CaData::File("example.crt".to_owned())),
      ..Flags::default()
    }
  );
}

#[test]
fn info_with_cafile() {
  let r = flags_from_vec(svec![
    "ende",
    "info",
    "--cert",
    "example.crt",
    "https://example.com"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Info(InfoFlags {
        json: false,
        file: Some("https://example.com".to_string()),
      }),
      ca_data: Some(CaData::File("example.crt".to_owned())),
      ..Flags::default()
    }
  );
}

#[test]
fn doc() {
  let r = flags_from_vec(svec!["ende", "doc", "--json", "path/to/module.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        json: true,
        html: None,
        lint: false,
        source_files: DocSourceFileFlag::Paths(svec!["path/to/module.ts"]),
        filter: None,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "doc", "--html", "path/to/module.ts"]);
  assert!(r.is_ok());

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "--html",
    "--name=My library",
    "path/to/module.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        json: false,
        lint: false,
        html: Some(DocHtmlFlag {
          name: Some("My library".to_string()),
          category_docs_path: None,
          symbol_redirect_map_path: None,
          default_symbol_map_path: None,
          strip_trailing_html: false,
          output: String::from("./docs/"),
        }),
        source_files: DocSourceFileFlag::Paths(svec!["path/to/module.ts"]),
        filter: None,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "--html",
    "--name=My library",
    "--lint",
    "--output=./foo",
    "path/to/module.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        json: false,
        html: Some(DocHtmlFlag {
          name: Some("My library".to_string()),
          category_docs_path: None,
          symbol_redirect_map_path: None,
          default_symbol_map_path: None,
          strip_trailing_html: false,
          output: String::from("./foo"),
        }),
        lint: true,
        source_files: DocSourceFileFlag::Paths(svec!["path/to/module.ts"]),
        filter: None,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "doc", "--html", "--name=My library",]);
  assert!(r.is_err());

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "--filter",
    "SomeClass.someField",
    "path/to/module.ts",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        json: false,
        html: None,
        lint: false,
        source_files: DocSourceFileFlag::Paths(vec![
          "path/to/module.ts".to_string()
        ]),
        filter: Some("SomeClass.someField".to_string()),
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "doc"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        json: false,
        html: None,
        lint: false,
        source_files: Default::default(),
        filter: None,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "--filter",
    "Deno.Listener",
    "--builtin"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        lint: false,
        json: false,
        html: None,
        source_files: DocSourceFileFlag::Builtin,
        filter: Some("Deno.Listener".to_string()),
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "--no-remote",
    "--private",
    "path/to/module.js"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: true,
        lint: false,
        json: false,
        html: None,
        source_files: DocSourceFileFlag::Paths(svec!["path/to/module.js"]),
        filter: None,
      }),
      no_remote: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "path/to/module.js",
    "path/to/module2.js"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        lint: false,
        json: false,
        html: None,
        source_files: DocSourceFileFlag::Paths(vec![
          "path/to/module.js".to_string(),
          "path/to/module2.js".to_string()
        ]),
        filter: None,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "path/to/module.js",
    "--builtin",
    "path/to/module2.js"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        json: false,
        html: None,
        lint: false,
        source_files: DocSourceFileFlag::Paths(vec![
          "path/to/module.js".to_string(),
          "path/to/module2.js".to_string()
        ]),
        filter: None,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "doc", "--lint",]);
  assert!(r.is_err());

  let r = flags_from_vec(svec![
    "ende",
    "doc",
    "--lint",
    "path/to/module.js",
    "path/to/module2.js"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Doc(DocFlags {
        private: false,
        lint: true,
        json: false,
        html: None,
        source_files: DocSourceFileFlag::Paths(vec![
          "path/to/module.js".to_string(),
          "path/to/module2.js".to_string()
        ]),
        filter: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn inspect_default_host() {
  let r = flags_from_vec(svec!["ende", "run", "--inspect", "foo.js"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "foo.js".to_string(),
      )),
      inspect: Some("127.0.0.1:9229".parse().unwrap()),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn inspect_wait() {
  let r = flags_from_vec(svec!["ende", "--inspect-wait", "foo.js"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "foo.js".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      inspect_wait: Some("127.0.0.1:9229".parse().unwrap()),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--inspect-wait=127.0.0.1:3567",
    "foo.js"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "foo.js".to_string(),
      )),
      inspect_wait: Some("127.0.0.1:3567".parse().unwrap()),
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn compile() {
  let r = flags_from_vec(svec![
    "ende",
    "compile",
    "https://examples.ende.sh/color-logging.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Compile(CompileFlags {
        source_file: "https://examples.ende.sh/color-logging.ts".to_string(),
        output: None,
        args: vec![],
        target: None,
        no_terminal: false,
        icon: None,
        include: Default::default(),
        exclude: Default::default(),
        eszip: false,
        self_extracting: false,
        app_name: None,
        engine: Default::default(),
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn compile_and_desktop_engine() {
  let flags =
    flags_from_vec(svec!["ende", "compile", "--engine", "quickjs", "main.ts"])
      .unwrap();
  let EndeSubcommand::Compile(compile) = flags.subcommand else {
    panic!("expected compile subcommand");
  };
  assert_eq!(compile.engine, JavaScriptEngine::QuickJs);

  let flags =
    flags_from_vec(svec!["ende", "desktop", "--engine", "quickjs", "main.tsx"])
      .unwrap();
  let EndeSubcommand::Desktop(desktop) = flags.subcommand else {
    panic!("expected desktop subcommand");
  };
  assert_eq!(desktop.engine, JavaScriptEngine::QuickJs);
}

#[test]
fn compile_and_desktop_reject_unreleased_targets() {
  // Ende releases build no endert for these triples, so `--target` must
  // reject them for both compile and desktop. A released triple is still
  // accepted, so the rejections aren't coming from some other parse error.
  for (subcommand, entry) in [("compile", "main.ts"), ("desktop", "main.tsx")] {
    assert!(
      flags_from_vec(svec![
        "ende",
        subcommand,
        "--target=aarch64-apple-darwin",
        entry
      ])
      .is_ok()
    );
    for target in ["x86_64-apple-darwin", "aarch64-pc-windows-msvc"] {
      let target_arg = format!("--target={target}");
      assert!(
        flags_from_vec(svec!["ende", subcommand, target_arg, entry]).is_err(),
        "{subcommand} accepted {target}"
      );
    }
  }
}

#[test]
fn desktop_backend_default() {
  let r = flags_from_vec(svec!["ende", "desktop", "main.tsx"]);
  let flags = r.unwrap();
  let EndeSubcommand::Desktop(desktop) = flags.subcommand else {
    panic!("expected desktop subcommand");
  };
  assert_eq!(desktop.source_file, "main.tsx");
  // No --backend flag leaves the field unset so `desktop.backend` in
  // ende.json (or the webview default) can take effect during config merge.
  assert_eq!(desktop.backend.as_deref(), None);
}

#[test]
fn desktop_backend_explicit() {
  let r =
    flags_from_vec(svec!["ende", "desktop", "--backend", "cef", "main.tsx"]);
  let flags = r.unwrap();
  let EndeSubcommand::Desktop(desktop) = flags.subcommand else {
    panic!("expected desktop subcommand");
  };
  assert_eq!(desktop.backend.as_deref(), Some("cef"));
}

#[test]
fn compile_watch_with_no_clear_screen() {
  let r = flags_from_vec(svec![
    "ende",
    "compile",
    "--watch",
    "--no-clear-screen",
    "main.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Compile(CompileFlags {
        source_file: "main.ts".to_string(),
        output: None,
        args: vec![],
        target: None,
        no_terminal: false,
        icon: None,
        include: Default::default(),
        exclude: Default::default(),
        eszip: false,
        self_extracting: false,
        app_name: None,
        engine: Default::default(),
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      watch: Some(WatchFlagsWithPaths {
        paths: vec![],
        hmr: false,
        no_clear_screen: true,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn compile_with_flags() {
  // (Ende only.) `--lock` takes its path after `=`.
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "compile", "--include", "include.txt", "--exclude", "exclude.txt", "--import-map", "import_map.json", "--no-code-cache", "--no-remote", "--config", "tsconfig.json", "--no-check", "--unsafely-ignore-certificate-errors", "--reload", "--lock=lock.json", "--cert", "example.crt", "--cached-only", "--location", "https:foo", "--allow-read", "--allow-net", "--v8-flags=--help", "--seed", "1", "--no-terminal", "--icon", "favicon.ico", "--output", "colors", "--env=.example.env", "https://examples.ende.sh/color-logging.ts", "foo", "bar", "-p", "8080"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Compile(CompileFlags {
        source_file: "https://examples.ende.sh/color-logging.ts".to_string(),
        output: Some(String::from("colors")),
        args: svec!["foo", "bar", "-p", "8080"],
        target: None,
        no_terminal: true,
        icon: Some(String::from("favicon.ico")),
        include: vec!["include.txt".to_string()],
        exclude: vec!["exclude.txt".to_string()],
        eszip: false,
        self_extracting: false,
        app_name: None,
        engine: Default::default(),
      }),
      import_map_path: Some("import_map.json".to_string()),
      no_remote: true,
      code_cache_enabled: false,
      config_flag: ConfigFlag::Path("tsconfig.json".to_owned()),
      type_check_mode: TypeCheckMode::None,
      reload: true,
      lock: Some(String::from("lock.json")),
      ca_data: Some(CaData::File("example.crt".to_string())),
      cached_only: true,
      location: Some(Url::parse("https://foo/").unwrap()),
      permissions: PermissionFlags {
        allow_read: Some(vec![]),
        allow_net: Some(vec![]),
        ..Default::default()
      },
      unsafely_ignore_certificate_errors: Some(vec![]),
      v8_flags: svec!["--help", "--random-seed=1"],
      seed: Some(1),
      env_file: Some(vec![".example.env".to_owned()]),
      ..Flags::default()
    }
  );
}

#[test]
fn coverage() {
  let r = flags_from_vec(svec!["ende", "coverage", "foo.json"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Coverage(CoverageFlags {
        files: FileFlags {
          include: vec!["foo.json".to_string()],
          ignore: vec![],
        },
        include: vec![r"^file:".to_string()],
        exclude: vec![r"test\.(js|mjs|ts|jsx|tsx)$".to_string()],
        ..CoverageFlags::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn coverage_with_threshold() {
  let r =
    flags_from_vec(svec!["ende", "coverage", "--threshold=80", "foo.json"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Coverage(CoverageFlags {
        files: FileFlags {
          include: vec!["foo.json".to_string()],
          ignore: vec![],
        },
        include: vec![r"^file:".to_string()],
        exclude: vec![r"test\.(js|mjs|ts|jsx|tsx)$".to_string()],
        threshold: Some(80),
        ..CoverageFlags::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn coverage_threshold_out_of_range() {
  // Percentages above 100 are rejected by the value parser.
  let r =
    flags_from_vec(svec!["ende", "coverage", "--threshold=150", "foo.json"]);
  assert!(r.is_err());
}

#[test]
fn coverage_with_lcov_and_out_file() {
  let r = flags_from_vec(svec![
    "ende",
    "coverage",
    "--lcov",
    "--output=foo.lcov",
    "foo.json"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Coverage(CoverageFlags {
        files: FileFlags {
          include: vec!["foo.json".to_string()],
          ignore: vec![],
        },
        include: vec![r"^file:".to_string()],
        exclude: vec![r"test\.(js|mjs|ts|jsx|tsx)$".to_string()],
        r#type: CoverageType::Lcov,
        threshold: None,
        output: Some(String::from("foo.lcov")),
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn coverage_with_default_files() {
  let r = flags_from_vec(svec!["ende", "coverage",]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Coverage(CoverageFlags {
        files: FileFlags {
          include: vec!["coverage".to_string()],
          ignore: vec![],
        },
        include: vec![r"^file:".to_string()],
        exclude: vec![r"test\.(js|mjs|ts|jsx|tsx)$".to_string()],
        ..CoverageFlags::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn location_with_bad_scheme() {
  #[rustfmt::skip]
    let r = flags_from_vec(svec!["ende", "run", "--location", "foo:", "mod.ts"]);
  assert!(r.is_err());
  assert!(
    r.unwrap_err()
      .to_string()
      .contains("Expected protocol \"http\" or \"https\"")
  );
}

// PORT-SKIP: test_config_path_args needs CLI-side cwd resolution; kept in cli/args/flags.rs

#[test]
fn test_no_clear_watch_flag_without_watch_flag() {
  let r = flags_from_vec(svec!["ende", "run", "--no-clear-screen", "foo.js"]);
  assert!(r.is_err());
  let error_message = r.unwrap_err().to_string();
  assert!(
    &error_message
      .contains("error: the following required arguments were not provided:")
  );
  // PORT-NOTE: clap renders the missing arg as `--watch[=<FILES>...]`; the
  // new parser reports the plain flag name.
  assert!(&error_message.contains("--watch"));
}

#[test]
fn task_subcommand() {
  let r = flags_from_vec(svec!["ende", "task", "build", "hello", "world",]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      argv: svec!["hello", "world"],
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "--cwd", "foo", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: Some("foo".to_string()),
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "--filter", "*", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: Some("*".to_string()),
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "--recursive", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: true,
        members: false,
        filter: Some("*".to_string()),
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "-r", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: true,
        members: false,
        filter: Some("*".to_string()),
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "--members", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: true,
        filter: Some("*".to_string()),
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "--members", "-r", "build"]);
  assert!(r.is_err());

  let r =
    flags_from_vec(svec!["ende", "task", "--members", "-f", "*", "build"]);
  assert!(r.is_err());

  let r = flags_from_vec(svec!["ende", "task", "--eval", "echo 1"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("echo 1".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: true,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "task", "--eval"]);
  assert!(r.is_err());
}

#[test]
fn task_subcommand_jobs() {
  // `--jobs`, its `--concurrency` alias, and the `-j` short form all parse
  // to the same value.
  for args in [
    svec!["ende", "task", "--jobs", "1", "build"],
    svec!["ende", "task", "--concurrency", "1", "build"],
    svec!["ende", "task", "-j", "1", "build"],
  ] {
    let r = flags_from_vec(args.clone());
    assert_eq!(
      r.unwrap(),
      Flags {
        subcommand: EndeSubcommand::Task(TaskFlags {
          cwd: None,
          task: Some("build".to_string()),
          is_run: false,
          recursive: false,
          members: false,
          filter: None,
          eval: false,
          no_prefix: false,
          concurrency: Some(NonZeroUsize::new(1).unwrap()),
          if_present: false,
          output: OutputFormat::Human,
        }),
        ..Flags::default()
      },
      "unexpected parse for {args:?}"
    );
  }

  // Reject zero, negative, and non-numeric values.
  for invalid in ["0", "-1", "abc"] {
    let r = flags_from_vec(svec!["ende", "task", "--jobs", invalid, "build"]);
    assert!(r.is_err(), "expected error for value {invalid:?}");
  }
}

#[test]
fn task_subcommand_double_hyphen() {
  let r = flags_from_vec(svec![
    "ende",
    "task",
    "-c",
    "ende.json",
    "build",
    "--",
    "hello",
    "world",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      argv: svec!["--", "hello", "world"],
      config_flag: ConfigFlag::Path("ende.json".to_owned()),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende", "task", "--cwd", "foo", "build", "--", "hello", "world"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: Some("foo".to_string()),
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      argv: svec!["--", "hello", "world"],
      ..Flags::default()
    }
  );
}

#[test]
fn task_subcommand_double_hyphen_only() {
  // edge case, but it should forward
  let r = flags_from_vec(svec!["ende", "task", "build", "--"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      argv: svec!["--"],
      ..Flags::default()
    }
  );
}

#[test]
fn task_following_arg() {
  let r = flags_from_vec(svec!["ende", "task", "build", "-1", "--test"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      argv: svec!["-1", "--test"],
      ..Flags::default()
    }
  );
}

#[test]
fn task_following_double_hyphen_arg() {
  let r = flags_from_vec(svec!["ende", "task", "build", "--test"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      argv: svec!["--test"],
      ..Flags::default()
    }
  );
}

#[test]
fn task_with_global_flags() {
  // can fail if the custom parser in task_parse() starts at the wrong index
  let r = flags_from_vec(svec!["ende", "--quiet", "task", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      log_level: Some(log::Level::Error),
      ..Flags::default()
    }
  );
}

#[test]
fn task_subcommand_empty() {
  let r = flags_from_vec(svec!["ende", "task"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: None,
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn task_subcommand_config() {
  let r = flags_from_vec(svec!["ende", "task", "--config", "ende.jsonc"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: None,
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      config_flag: ConfigFlag::Path("ende.jsonc".to_string()),
      ..Flags::default()
    }
  );
}

#[test]
fn task_subcommand_config_short() {
  let r = flags_from_vec(svec!["ende", "task", "-c", "ende.jsonc"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: None,
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      config_flag: ConfigFlag::Path("ende.jsonc".to_string()),
      ..Flags::default()
    }
  );
}

#[test]
fn task_subcommand_noconfig_invalid() {
  let r = flags_from_vec(svec!["ende", "task", "--no-config"]);
  assert!(r.is_err());
}

#[test]
fn task_subcommand_env_file() {
  let r = flags_from_vec(svec!["ende", "task", "--env-file", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      env_file: Some(vec![".env".to_owned()]),
      env_file_default: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "task",
    "--env-file=.env.dev",
    "--env-file=.env.local",
    "build"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: false,
        output: OutputFormat::Human,
      }),
      env_file: Some(vec![".env.dev".to_owned(), ".env.local".to_owned()]),
      ..Flags::default()
    }
  );
}

#[test]
fn task_subcommand_if_present() {
  let r = flags_from_vec(svec!["ende", "task", "--if-present", "build"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Task(TaskFlags {
        cwd: None,
        task: Some("build".to_string()),
        is_run: false,
        recursive: false,
        members: false,
        filter: None,
        eval: false,
        no_prefix: false,
        concurrency: None,
        if_present: true,
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bench_with_flags() {
  let r = flags_from_vec(svec![
    "ende",
    "bench",
    "--json",
    "--no-remote",
    "--no-run",
    "--filter",
    "- foo",
    "--location",
    "https:foo",
    "--allow-net",
    "dir1/",
    "dir2/",
    "--",
    "arg1",
    "arg2"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Bench(BenchFlags {
        filter: Some("- foo".to_string()),
        json: true,
        no_run: true,
        files: FileFlags {
          include: vec!["dir1/".to_string(), "dir2/".to_string()],
          ignore: vec![],
        },
        permit_no_files: false,
      }),
      no_remote: true,
      type_check_mode: TypeCheckMode::Local,
      location: Some(Url::parse("https://foo/").unwrap()),
      permissions: PermissionFlags {
        allow_net: Some(vec![]),
        no_prompt: true,
        ..Default::default()
      },
      argv: svec!["arg1", "arg2"],
      ..Flags::default()
    }
  );
}

#[test]
fn bench_watch() {
  let r = flags_from_vec(svec!["ende", "bench", "--watch"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Bench(BenchFlags {
        filter: None,
        json: false,
        no_run: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: false
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      watch: Some(Default::default()),
      ..Flags::default()
    }
  );
}

#[test]
fn bench_watch_with_paths() {
  let r = flags_from_vec(svec!["ende", "bench", "--watch=foo,bar"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Bench(BenchFlags {
        ..Default::default()
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      watch: Some(WatchFlagsWithPaths {
        hmr: false,
        paths: vec![String::from("foo"), String::from("bar")],
        no_clear_screen: false,
        exclude: vec![],
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn minimum_dependency_age_alias() {
  for flag in ["--minimum-dependency-age=0", "--min-dep-age=0"] {
    let flags =
      flags_from_vec(svec!["ende", "run", flag, "script.ts"]).unwrap();
    assert_eq!(
      flags.minimum_dependency_age,
      Some(NewestDependencyDate::Disabled)
    );
  }
}

#[test]
fn bench_no_files() {
  let r = flags_from_vec(svec!["ende", "bench", "--permit-no-files"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Bench(BenchFlags {
        filter: None,
        json: false,
        no_run: false,
        files: FileFlags {
          include: vec![],
          ignore: vec![],
        },
        permit_no_files: true
      }),
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );
}

#[test]
fn run_with_check() {
  let r = flags_from_vec(svec!["ende", "run", "--check", "script.ts",]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "run", "--check=all", "script.ts",]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      type_check_mode: TypeCheckMode::All,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  // (Ende only.) An unknown value is an error; clap ignored it.
  let r = flags_from_vec(svec!["ende", "--check=foo", "script.ts",]);
  assert_eq!(r.unwrap_err().kind, CliErrorKind::InvalidValue);

  let r =
    flags_from_vec(svec!["ende", "run", "--no-check", "--check", "script.ts",]);
  assert!(r.is_err());
}

#[test]
fn no_config() {
  let r = flags_from_vec(svec!["ende", "run", "--no-config", "script.ts",]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags::new_default(
        "script.ts".to_string(),
      )),
      config_flag: ConfigFlag::Disabled,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--config",
    "ende.json",
    "--no-config",
    "script.ts",
  ]);
  assert!(r.is_err());
}

#[test]
fn init() {
  let r = flags_from_vec(svec!["ende", "init"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: None,
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "init", "foo"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: None,
        package_args: vec![],
        dir: Some(String::from("foo")),
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "init", "--quiet"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: None,
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      log_level: Some(Level::Error),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "init", "--lib"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: None,
        package_args: vec![],
        dir: None,
        lib: true,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "init", "--serve"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: None,
        package_args: vec![],
        dir: None,
        lib: false,
        serve: true,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "init", "foo", "--lib"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: None,
        package_args: vec![],
        dir: Some(String::from("foo")),
        lib: true,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  // --jsr basic
  let r = flags_from_vec(svec!["ende", "init", "--jsr", "@denotest/create"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@denotest/create".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  // --jsr with jsr: prefix already present
  let r = flags_from_vec(svec!["ende", "init", "--jsr", "jsr:@scope/init"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@scope/init".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  // --jsr with --yes
  let r =
    flags_from_vec(svec!["ende", "init", "--jsr", "--yes", "@denotest/create"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@denotest/create".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: true,
      }),
      ..Flags::default()
    }
  );

  // --jsr with extra args
  let r = flags_from_vec(svec![
    "ende",
    "init",
    "--jsr",
    "@denotest/create",
    "my-project"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@denotest/create".to_string()),
        package_args: svec!["my-project"],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  // --jsr conflicts with --lib, --serve, --empty
  let r = flags_from_vec(svec!["ende", "init", "--jsr", "--lib", "@foo/bar"]);
  assert!(r.is_err());

  // --jsr without package name
  let r = flags_from_vec(svec!["ende", "init", "--jsr"]);
  assert!(r.is_err());
}

#[test]
fn create() {
  let r = flags_from_vec(svec!["ende", "create"]);
  assert!(r.is_err());

  let r = flags_from_vec(svec!["ende", "create", "vite"]);
  assert!(r.is_err());

  let r = flags_from_vec(svec!["ende", "create", "npm:vite", "my-project"]);
  assert!(r.is_err());

  let r =
    flags_from_vec(svec!["ende", "create", "npm:vite", "--", "my-project"]);
  assert!(
    r.unwrap_err()
      .to_string()
      .contains("npm packages are not supported in Ende (found 'npm:vite').")
  );

  // `--npm` was removed; `--jsr` treats unprefixed names as JSR packages.
  let r = flags_from_vec(svec!["ende", "create", "--npm", "vite"]);
  assert!(r.is_err());

  let r = flags_from_vec(svec!["ende", "create", "--jsr", "@scope/init"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@scope/init".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "create", "jsr:@std/http/file-server"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@std/http/file-server".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "create", "jsr:@scope/init"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@scope/init".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "create", "--yes", "jsr:@scope/init"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@scope/init".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: true,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "create",
    "jsr:@scope/init",
    "--",
    "my-project"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@scope/init".to_string()),
        package_args: svec!["my-project"],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  // empty jsr: prefix
  let r = flags_from_vec(svec!["ende", "create", "jsr:"]);
  assert!(r.is_err());

  // --jsr flag
  let r = flags_from_vec(svec!["ende", "create", "--jsr", "@scope/init"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@scope/init".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: false,
      }),
      ..Flags::default()
    }
  );

  // --jsr with --yes
  let r =
    flags_from_vec(svec!["ende", "create", "--jsr", "--yes", "@scope/init"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Init(InitFlags {
        package: Some("jsr:@scope/init".to_string()),
        package_args: vec![],
        dir: None,
        lib: false,
        serve: false,
        empty: false,
        yes: true,
      }),
      ..Flags::default()
    }
  );

  // npm packages are not supported
  let r = flags_from_vec(svec!["ende", "create", "--jsr", "npm:vite"]);
  assert!(r.is_err());

  let r = flags_from_vec(svec!["ende", "create", "npm:"]);
  assert!(r.is_err());
}

#[test]
fn jupyter_subcommand_removed() {
  for args in [
    svec!["ende", "jupyter"],
    svec!["ende", "jupyter", "--install"],
    svec!["ende", "jupyter", "--kernel", "--conn", "path/to/conn/file"],
  ] {
    let err = flags_from_vec(args).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::UnknownSubcommand);
    assert_eq!(err.message, "unknown command 'jupyter'");
  }
}

#[test]
fn publish_args() {
  let r = flags_from_vec(svec![
    "ende",
    "publish",
    "--no-provenance",
    "--dry-run",
    "--allow-slow-types",
    "--allow-dirty",
    "--token=asdf",
    "--set-version=1.0.1",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Publish(PublishFlags {
        token: Some("asdf".to_string()),
        token_file: None,
        dry_run: true,
        allow_slow_types: true,
        allow_dirty: true,
        no_provenance: true,
        set_version: Some("1.0.1".to_string()),
      }),
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );
}

#[test]
fn add_or_install_subcommand() {
  let r = flags_from_vec(svec!["ende", "add"]);
  r.unwrap_err();
  for cmd in ["add", "install"] {
    let mk_flags = |flags: AddFlags| -> Flags {
      match cmd {
        "add" => Flags {
          subcommand: EndeSubcommand::Add(flags),
          ..Flags::default()
        },
        "install" => Flags {
          subcommand: EndeSubcommand::Install(InstallFlags::Local(
            InstallFlagsLocal::Add(flags),
          )),
          ..Flags::default()
        },
        _ => unreachable!(),
      }
    };

    {
      let r = flags_from_vec(svec!["ende", cmd, "@david/which"]);
      assert_eq!(
        r.unwrap(),
        mk_flags(AddFlags {
          packages: svec!["@david/which"],
          no_save: false,
          lockfile_only: false,
          save_exact: false,
          unscoped: false,
        })
      );
    }
    {
      let r = flags_from_vec(svec![
        "ende",
        cmd,
        "--frozen",
        "--lockfile-only",
        "@david/which",
        "@luca/hello"
      ]);
      let mut expected_flags = mk_flags(AddFlags {
        packages: svec!["@david/which", "@luca/hello"],
        no_save: false,
        lockfile_only: true,
        save_exact: false,
        unscoped: false,
      });
      expected_flags.frozen_lockfile = Some(true);
      assert_eq!(r.unwrap(), expected_flags);
    }
    {
      let r = flags_from_vec(svec!["ende", cmd, "--no-save", "jsr:@std/fs"]);
      assert_eq!(
        r.unwrap(),
        mk_flags(AddFlags {
          packages: svec!["jsr:@std/fs"],
          no_save: true,
          lockfile_only: false,
          save_exact: false,
          unscoped: false,
        }),
      );
    }
    {
      let r =
        flags_from_vec(svec!["ende", cmd, "--unscoped", "jsr:@david/which"]);
      assert_eq!(
        r.unwrap(),
        mk_flags(AddFlags {
          packages: svec!["jsr:@david/which"],
          no_save: false,
          lockfile_only: false,
          save_exact: false,
          unscoped: true,
        }),
      );
    }
  }

  {
    let r = flags_from_vec(svec![
      "ende",
      "add",
      "--allow-import=example.com",
      "@david/which"
    ]);
    assert_eq!(
      r.unwrap(),
      Flags {
        subcommand: EndeSubcommand::Add(AddFlags {
          packages: svec!["@david/which"],
          no_save: false,
          lockfile_only: false,
          save_exact: false,
          unscoped: false,
        }),
        permissions: PermissionFlags {
          allow_import: Some(svec!["example.com"]),
          ..Default::default()
        },
        ..Flags::default()
      }
    );
  }
}

#[test]
fn remove_subcommand() {
  let r = flags_from_vec(svec!["ende", "remove"]);
  r.unwrap_err();

  let r = flags_from_vec(svec!["ende", "remove", "@david/which"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Remove(RemoveFlags {
        packages: svec!["@david/which"],
        lockfile_only: false,
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "remove",
    "--frozen",
    "--lockfile-only",
    "@david/which",
    "@luca/hello"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Remove(RemoveFlags {
        packages: svec!["@david/which", "@luca/hello"],
        lockfile_only: true,
      }),
      frozen_lockfile: Some(true),
      ..Flags::default()
    }
  );
}

#[test]
fn remove_global_alias_for_uninstall() {
  // `deno remove --global <name>` is an alias for `deno uninstall --global
  // <name>` and produces the exact same subcommand.
  for global_flag in ["--global", "-g"] {
    let r = flags_from_vec(svec!["ende", "remove", global_flag, "file_server"]);
    assert_eq!(
      r.unwrap(),
      Flags {
        subcommand: EndeSubcommand::Uninstall(UninstallFlags {
          kind: UninstallKind::Global(UninstallFlagsGlobal {
            packages: svec!["file_server"],
            root: None,
          }),
        }),
        ..Flags::default()
      }
    );
  }

  // `--root` is honored, just like `ende uninstall --global --root`.
  let r = flags_from_vec(svec![
    "ende",
    "remove",
    "-g",
    "--root",
    "/user/foo/bar",
    "file_server"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Uninstall(UninstallFlags {
        kind: UninstallKind::Global(UninstallFlagsGlobal {
          packages: svec!["file_server"],
          root: Some("/user/foo/bar".to_string()),
        }),
      }),
      ..Flags::default()
    }
  );

  // A global removal accepts multiple executables, like `ende uninstall
  // --global`.
  let r = flags_from_vec(svec!["ende", "remove", "-g", "file_server", "chalk"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Uninstall(UninstallFlags {
        kind: UninstallKind::Global(UninstallFlagsGlobal {
          packages: svec!["file_server", "chalk"],
          root: None,
        }),
      }),
      ..Flags::default()
    }
  );

  // `--root` requires `--global`.
  let r =
    flags_from_vec(svec!["ende", "remove", "--root", "/tmp", "@std/path"]);
  assert!(r.is_err());

  // Without `--global`, removal stays a config-file dependency removal.
  let r = flags_from_vec(svec!["ende", "remove", "@david/which"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Remove(RemoveFlags {
        packages: svec!["@david/which"],
        lockfile_only: false,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn run_with_frozen_lockfile() {
  let cases = [
    (Some("--frozen"), Some(true)),
    (Some("--frozen=true"), Some(true)),
    (Some("--frozen=false"), Some(false)),
    (None, None),
  ];
  for (flag, frozen) in cases {
    let mut args = svec!["ende", "run"];
    if let Some(f) = flag {
      args.push(f.into());
    }
    args.push("script.ts".into());
    let r = flags_from_vec(args);
    assert_eq!(
      r.unwrap(),
      Flags {
        subcommand: EndeSubcommand::Run(RunFlags::new_default(
          "script.ts".to_string(),
        )),
        frozen_lockfile: frozen,
        code_cache_enabled: true,
        ..Flags::default()
      }
    );
  }
}

#[test]
fn x_install_alias() {
  let cases = [
    // (Ende only.) No name means `dx`, as the help says.
    (svec!["ende", "x", "--install-alias"], EndeXShimName::Dx),
    (svec!["ende", "x", "--install-alias=dx"], EndeXShimName::Dx),
    (
      svec!["ende", "x", "--install-alias=endex"],
      EndeXShimName::Endex,
    ),
    (
      svec!["ende", "x", "--install-alias=dnx"],
      EndeXShimName::Dnx,
    ),
    // `denox` is no longer a built-in name, so it gets a script shim.
    (
      svec!["ende", "x", "--install-alias=denox"],
      EndeXShimName::Other("denox".to_string()),
    ),
  ];
  for (args, name) in cases {
    let flags = flags_from_vec(args.clone()).unwrap();
    assert_eq!(
      flags.subcommand,
      EndeSubcommand::X(XFlags {
        kind: XFlagsKind::InstallAlias(name),
      }),
      "{args:?}"
    );
  }
}

#[test]
fn bare_run() {
  let r = flags_from_vec(svec!["ende", "--no-config", "script.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        bare: true,
        coverage_dir: None,
        print_task_list: false,
      }),
      config_flag: ConfigFlag::Disabled,
      code_cache_enabled: true,
      ..Flags::default()
    }
  );
}

#[test]
fn bare_global() {
  let r = flags_from_vec(svec!["ende", "--log-level=debug"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: None,
        eval: None,
        is_default_command: true,
        json: false,
      }),
      log_level: Some(Level::Debug),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn repl_user_args() {
  let r = flags_from_vec(svec!["ende", "repl", "foo"]);
  assert!(r.is_err());
  let r = flags_from_vec(svec!["ende", "repl", "--", "foo"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Repl(ReplFlags {
        eval_files: None,
        eval: None,
        is_default_command: false,
        json: false,
      }),
      argv: svec!["foo"],
      ..Flags::default()
    }
  );
}

#[test]
fn bare_with_flag_no_file() {
  let r = flags_from_vec(svec!["ende", "--no-config"]);

  let err = r.unwrap_err();
  assert!(err.to_string().contains("error: [SCRIPT_ARG] may only be omitted with --v8-flags=--help, else to use the repl with arguments, please use the `ende repl` subcommand"));
  assert!(
    err
      .to_string()
      .contains("Usage: ende [OPTIONS] [COMMAND] [SCRIPT_ARG]...")
  );
}

// PORT-SKIP: equal_help_output walks the whole CommandDef tree; kept in cli/args/flags.rs

#[test]
fn ci_subcommand_defaults() {
  let r = flags_from_vec(svec!["ende", "ci"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Ci(CiFlags::default()),
      frozen_lockfile: Some(true),
      ..Flags::default()
    }
  );
}

#[test]
fn install_permissions_non_global() {
  let r =
    flags_from_vec(svec!["ende", "install", "--allow-net", "jsr:@std/fs"]);

  assert!(
    r.unwrap_err()
      .to_string()
      .contains("Note: Permission flags can only be used in a global setting")
  );
}

#[test]
fn serve_with_allow_all() {
  let r = flags_from_vec(svec!["ende", "serve", "--allow-all", "./main.ts"]);
  let flags = r.unwrap();
  assert_eq!(
    &flags,
    &Flags {
      subcommand: EndeSubcommand::Serve(ServeFlags::new_default(
        "./main.ts".into(),
        8000,
        "0.0.0.0"
      )),
      permissions: PermissionFlags {
        allow_all: true,
        allow_net: None,
        ..Default::default()
      },
      code_cache_enabled: true,
      ..Default::default()
    }
  );
}

#[test]
fn escape_and_split_commas_test() {
  assert_eq!(escape_and_split_commas("foo".to_string()).unwrap(), ["foo"]);
  assert!(escape_and_split_commas("foo,".to_string()).is_err());
  assert_eq!(
    escape_and_split_commas("foo,,".to_string()).unwrap(),
    ["foo,"]
  );
  assert!(escape_and_split_commas("foo,,,".to_string()).is_err());
  assert_eq!(
    escape_and_split_commas("foo,,,,".to_string()).unwrap(),
    ["foo,,"]
  );
  assert_eq!(
    escape_and_split_commas("foo,bar".to_string()).unwrap(),
    ["foo", "bar"]
  );
  assert_eq!(
    escape_and_split_commas("foo,,bar".to_string()).unwrap(),
    ["foo,bar"]
  );
  assert_eq!(
    escape_and_split_commas("foo,,,bar".to_string()).unwrap(),
    ["foo,", "bar"]
  );
}

#[test]
fn path_permission_flags_escape_commas() {
  for flag in [
    "--allow-read",
    "-R",
    "--deny-read",
    "--ignore-read",
    "--allow-write",
    "-W",
    "--deny-write",
    "--allow-ffi",
    "--deny-ffi",
  ] {
    for (value, expected) in [
      ("foo", svec!["foo"]),
      ("foo,bar", svec!["foo", "bar"]),
      ("foo,,bar,baz", svec!["foo,bar", "baz"]),
      (",,foo", svec![",foo"]),
      ("foo,,", svec!["foo,"]),
      ("foo,,,,", svec!["foo,,"]),
      ("foo,,,bar", svec!["foo,", "bar"]),
      ("foo,,,,bar", svec!["foo,,bar"]),
      ("資料,,data", svec!["資料,data"]),
    ] {
      let flags = flags_from_vec(svec![
        "ende",
        "run",
        format!("{flag}={value}"),
        format!("{flag}=other,,path,plain"),
        "script.ts"
      ])
      .unwrap();
      let actual = match flag {
        "--allow-read" | "-R" => flags.permissions.allow_read,
        "--deny-read" => flags.permissions.deny_read,
        "--ignore-read" => flags.permissions.ignore_read,
        "--allow-write" | "-W" => flags.permissions.allow_write,
        "--deny-write" => flags.permissions.deny_write,
        "--allow-ffi" => flags.permissions.allow_ffi,
        "--deny-ffi" => flags.permissions.deny_ffi,
        _ => unreachable!(),
      };
      let mut expected = expected;
      expected.extend(svec!["other,path", "plain"]);
      assert_eq!(actual, Some(expected), "{flag}={value}");
    }
  }
}

#[test]
fn path_permission_flags_reject_empty_values() {
  for flag in [
    "--allow-read",
    "--deny-read",
    "--ignore-read",
    "--allow-write",
    "--deny-write",
    "--allow-ffi",
    "--deny-ffi",
  ] {
    for value in ["", ",", ",foo", "foo,", "foo,,,"] {
      let err = flags_from_vec(svec![
        "ende",
        "run",
        format!("{flag}={value}"),
        "script.ts"
      ])
      .unwrap_err();
      assert_eq!(err.kind, CliErrorKind::InvalidValue, "{flag}={value}");
    }
  }
}

#[test]
fn net_flag_with_url() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-net=https://example.com",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap_err().to_string(),
    "error: invalid value 'https://example.com': URLs are not supported, only domains and IPs"
  );
}

#[test]
fn flag_before_subcommand() {
  // PORT-NOTE: clap appends a `Usage: ende repl [OPTIONS] [-- [ARGS]...]`
  // trailer; the new parser reports only the error and the tip.
  let r = flags_from_vec(svec!["ende", "--allow-net", "repl"]);
  assert_eq!(
    r.unwrap_err().to_string(),
    "error: unexpected argument '--allow-net' found

  tip: 'repl --allow-net' exists"
  )
}

#[test]
fn flag_before_subcommand_not_supported() {
  // `lint` does not accept `--allow-all`, so the error must not claim that
  // `lint --allow-all` exists (see issue #27336).
  // PORT-NOTE: clap appends a `Usage: ende lint [OPTIONS] [files]...`
  // trailer; the new parser reports only the error.
  let r = flags_from_vec(svec!["ende", "--allow-all", "lint"]);
  assert_eq!(
    r.unwrap_err().to_string(),
    "error: unexpected argument '--allow-all' found"
  )
}

#[test]
fn allow_all_conflicts_allow_perms() {
  let flags = [
    "--allow-read",
    "--allow-write",
    "--allow-net",
    "--allow-env",
    "--allow-run",
    "--allow-sys",
    "--allow-ffi",
    "--allow-import",
  ];
  for flag in flags {
    let r = flags_from_vec(svec!["ende", "run", "--allow-all", flag, "foo.ts"]);
    assert!(r.is_err());
  }
}

#[test]
fn allow_import_with_url() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-import=https://example.com",
    "script.ts"
  ]);
  assert_eq!(
    r.unwrap_err().to_string(),
    "error: invalid value 'https://example.com': URLs are not supported, only domains and IPs"
  );
}

#[test]
fn deny_import_with_url() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--deny-import=https://example.com",
    "script.ts",
  ]);
  assert_eq!(
    r.unwrap_err().to_string(),
    "error: invalid value 'https://example.com': URLs are not supported, only domains and IPs"
  );
}

#[test]
fn outdated_subcommand() {
  let cases = [
    (
      svec![],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::PrintOutdated { compatible: false },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--recursive"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::PrintOutdated { compatible: false },
        recursive: true,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--recursive", "--compatible"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::PrintOutdated { compatible: true },
        recursive: true,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--update"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--update", "--latest"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: true,
          interactive: false,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--update", "--recursive"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: false,
        },
        recursive: true,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--update", "--lockfile-only"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: true,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--update", "@foo/bar"],
      OutdatedFlags {
        filters: svec!["@foo/bar"],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--latest"],
      OutdatedFlags {
        filters: svec![],
        kind: OutdatedKind::PrintOutdated { compatible: false },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--update", "--latest", "--interactive"],
      OutdatedFlags {
        filters: svec![],
        kind: OutdatedKind::Update {
          latest: true,
          interactive: true,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
  ];
  for (input, expected) in cases {
    let mut args = svec!["ende", "outdated"];
    args.extend(input);
    let r = flags_from_vec(args.clone()).unwrap();
    assert_eq!(
      r.subcommand,
      EndeSubcommand::Outdated(expected),
      "incorrect result for args: {:?}",
      args
    );
  }
}

#[test]
fn list_subcommand() {
  let cases = [
    (svec![], ListFlags::default()),
    (
      svec!["--recursive"],
      ListFlags {
        recursive: true,
        ..Default::default()
      },
    ),
    (
      svec!["--depth", "3"],
      ListFlags {
        depth: 3,
        ..Default::default()
      },
    ),
    (
      svec!["@foo/bar", "react*"],
      ListFlags {
        filters: svec!["@foo/bar", "react*"],
        output: OutputFormat::Human,
        ..Default::default()
      },
    ),
  ];
  for (input, expected) in cases {
    let mut args = svec!["ende", "list"];
    args.extend(input);
    let r = flags_from_vec(args.clone()).unwrap();
    assert_eq!(
      r.subcommand,
      EndeSubcommand::List(expected),
      "incorrect result for args: {:?}",
      args
    );
  }
}

#[test]
fn update_subcommand() {
  let cases = [
    (
      svec![],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--latest"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: true,
          interactive: false,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--recursive"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: false,
        },
        recursive: true,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--lockfile-only"],
      OutdatedFlags {
        filters: vec![],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: true,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["@foo/bar"],
      OutdatedFlags {
        filters: svec!["@foo/bar"],
        kind: OutdatedKind::Update {
          latest: false,
          interactive: false,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
    (
      svec!["--latest", "--interactive"],
      OutdatedFlags {
        filters: svec![],
        kind: OutdatedKind::Update {
          latest: true,
          interactive: true,
          lockfile_only: false,
        },
        recursive: false,
        output: OutputFormat::Human,
      },
    ),
  ];
  for (input, expected) in cases {
    let mut args = svec!["ende", "update"];
    args.extend(input);
    let r = flags_from_vec(args.clone()).unwrap();
    assert_eq!(
      r.subcommand,
      EndeSubcommand::Outdated(expected),
      "incorrect result for args: {:?}",
      args
    );
  }
}

#[test]
fn update_subcommand_frozen_flag() {
  let r = flags_from_vec(svec!["ende", "update", "--frozen=false"]).unwrap();
  assert_eq!(r.frozen_lockfile, Some(false));

  let r = flags_from_vec(svec!["ende", "update", "--frozen"]).unwrap();
  assert_eq!(r.frozen_lockfile, Some(true));
}

#[test]
fn outdated_subcommand_frozen_flag() {
  let r = flags_from_vec(svec!["ende", "outdated", "--frozen=false"]).unwrap();
  assert_eq!(r.frozen_lockfile, Some(false));
}

#[test]
fn clean_subcommand() {
  let cases = [
    (
      svec![],
      CleanFlags {
        except_paths: vec![],
        dry_run: false,
      },
    ),
    (
      svec!["--except", "path1"],
      CleanFlags {
        except_paths: vec!["path1".to_string()],
        dry_run: false,
      },
    ),
    (
      svec!["--except", "path1", "path2"],
      CleanFlags {
        except_paths: vec!["path1".to_string(), "path2".to_string()],
        dry_run: false,
      },
    ),
    (
      svec!["--except", "path1", "--dry-run"],
      CleanFlags {
        except_paths: vec!["path1".to_string()],
        dry_run: true,
      },
    ),
    (
      svec!["--dry-run"],
      CleanFlags {
        except_paths: vec![],
        dry_run: true,
      },
    ),
  ];
  for (input, expected) in cases {
    // `--except` builds a module graph of the retained paths, so it parses
    // with `--cached-only`; other invocations (e.g. `--dry-run` alone) don't.
    let cached_only = input.iter().any(|arg| arg == "--except");
    let mut args = svec!["ende", "clean"];
    args.extend(input);
    let r = flags_from_vec(args.clone())
      .inspect_err(|e| {
        #[allow(clippy::print_stderr, reason = "actually want to output")]
        {
          eprintln!("error: {:?} on input: {:?}", e, args);
        }
      })
      .unwrap();
    assert_eq!(
      r,
      Flags {
        subcommand: EndeSubcommand::Clean(expected),
        cached_only,
        ..Flags::default()
      },
      "incorrect result for args: {:?}",
      args
    );
  }
}

#[test]
fn check_with_v8_flags() {
  let flags =
    flags_from_vec(svec!["ende", "check", "--v8-flags=--help", "script.ts",])
      .unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Check(CheckFlags {
        files: svec!["script.ts"],
        doc: false,
        doc_only: false,
        check_js: false,
        json: false,
      }),
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: true,
      v8_flags: svec!["--help"],
      ..Flags::default()
    }
  );
}

#[test]
fn multiple_allow_all() {
  let flags = flags_from_vec(svec![
    "ende",
    "run",
    "--allow-all",
    "--inspect",
    "-A",
    "script.ts",
  ])
  .unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "script.ts".to_string(),
        ..Default::default()
      }),
      inspect: Some("127.0.0.1:9229".parse().unwrap()),
      code_cache_enabled: true,
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

#[test]
fn inspect_flag_parsing() {
  use std::net::IpAddr;
  use std::net::Ipv4Addr;

  let cases = vec![
    (
      "127.0.0.1:9229",
      SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 9229),
    ),
    (
      "192.168.0.1",
      SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 1)), 9229),
    ),
    (
      "10000",
      SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 10000),
    ),
    (
      ":10000",
      SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 10000),
    ),
    (
      ":0",
      SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 0),
    ),
    (
      "0",
      SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 0),
    ),
  ];

  for case in cases {
    let flags = flags_from_vec(svec![
      "ende",
      "run",
      &format!("--inspect={}", case.0),
      "script.ts",
    ])
    .unwrap();
    assert_eq!(
      flags,
      Flags {
        subcommand: EndeSubcommand::Run(RunFlags {
          script: "script.ts".to_string(),
          ..Default::default()
        }),
        inspect: Some(case.1),
        code_cache_enabled: true,
        ..Flags::default()
      }
    );
  }
}

/// Node accepts `--inspect=localhost:0` (and similar hostname forms); the
/// parser resolves them via DNS rather than rejecting or silently dropping
/// them. Ported from the clap-era `inspect_value_parser_resolves_hostnames`.
#[test]
fn inspect_resolves_hostnames() {
  let cases = [
    ("localhost:0", 0u16),
    ("localhost:1234", 1234),
    ("localhost", 9229),
  ];
  for (input, expected_port) in cases {
    let flags = flags_from_vec(svec![
      "ende",
      "run",
      &format!("--inspect={input}"),
      "foo.ts"
    ])
    .unwrap_or_else(|e| panic!("failed to parse {input:?}: {e}"));
    let addr = flags
      .inspect
      .unwrap_or_else(|| panic!("--inspect={input} did not set an address"));
    assert_eq!(addr.port(), expected_port, "port for {input:?}");
    assert!(
      addr.ip().is_loopback(),
      "expected loopback for {input:?}, got {}",
      addr.ip()
    );
  }
}

/// Non-hostname forms: bare port, bare `:port`, bare IP, and full `host:port`.
#[test]
fn inspect_address_forms() {
  let cases = [
    ("9222", "127.0.0.1:9222"),
    (":9222", "127.0.0.1:9222"),
    ("192.168.0.1", "192.168.0.1:9229"),
    ("192.168.0.1:8080", "192.168.0.1:8080"),
    ("[::1]:8080", "[::1]:8080"),
  ];
  for (input, expected) in cases {
    let flags = flags_from_vec(svec![
      "ende",
      "run",
      &format!("--inspect={input}"),
      "foo.ts"
    ])
    .unwrap_or_else(|e| panic!("failed to parse {input:?}: {e}"));
    assert_eq!(
      flags.inspect.map(|a| a.to_string()).as_deref(),
      Some(expected),
      "{input:?}"
    );
  }
}

/// An unresolvable host or out-of-range port is rejected outright rather than
/// silently dropping the flag.
#[test]
fn inspect_invalid_address_is_rejected() {
  for input in ["localhost:99999", ""] {
    let r = flags_from_vec(svec![
      "ende",
      "run",
      &format!("--inspect={input}"),
      "foo.ts"
    ]);
    assert!(r.is_err(), "expected --inspect={input:?} to be rejected");
  }
}

#[test]
fn inspect_publish_uid_flag_parsing() {
  // Test with both stderr and http
  let flags = flags_from_vec(svec![
    "ende",
    "run",
    "--inspect",
    "--inspect-publish-uid=stderr,http",
    "script.ts",
  ])
  .unwrap();
  assert_eq!(
    flags.inspect_publish_uid,
    Some(InspectPublishUid {
      console: true,
      http: true,
    })
  );

  // Test with only stderr
  let flags = flags_from_vec(svec![
    "ende",
    "run",
    "--inspect",
    "--inspect-publish-uid=stderr",
    "script.ts",
  ])
  .unwrap();
  assert_eq!(
    flags.inspect_publish_uid,
    Some(InspectPublishUid {
      console: true,
      http: false,
    })
  );

  // Test with only http
  let flags = flags_from_vec(svec![
    "ende",
    "run",
    "--inspect",
    "--inspect-publish-uid=http",
    "script.ts",
  ])
  .unwrap();
  assert_eq!(
    flags.inspect_publish_uid,
    Some(InspectPublishUid {
      console: false,
      http: true,
    })
  );

  // Test without the flag (should be None)
  let flags =
    flags_from_vec(svec!["ende", "run", "--inspect", "script.ts",]).unwrap();
  assert_eq!(flags.inspect_publish_uid, None);
}

#[test]
fn bump_version_patch() {
  let r = flags_from_vec(svec!["ende", "bump-version", "patch"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Patch),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_minor() {
  let r = flags_from_vec(svec!["ende", "bump-version", "minor"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Minor),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_major() {
  let r = flags_from_vec(svec!["ende", "bump-version", "major"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Major),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_prerelease() {
  let r = flags_from_vec(svec!["ende", "bump-version", "prerelease"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Prerelease),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_premajor() {
  let r = flags_from_vec(svec!["ende", "bump-version", "premajor"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Premajor),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_preminor() {
  let r = flags_from_vec(svec!["ende", "bump-version", "preminor"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Preminor),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_prepatch() {
  let r = flags_from_vec(svec!["ende", "bump-version", "prepatch"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Prepatch),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_no_args() {
  let r = flags_from_vec(svec!["ende", "bump-version"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags::default()),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_invalid_increment() {
  let r = flags_from_vec(svec!["ende", "bump-version", "invalid"]);
  assert!(r.is_err());
}

#[test]
fn bump_version_workspace_flags() {
  let r = flags_from_vec(svec![
    "ende",
    "bump-version",
    "--workspace",
    "--dry-run",
    "--start",
    "v1.0.0",
    "--base",
    "main",
    "--import-map",
    "import_map.json",
    "--release-notes",
    "Releases.md",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: None,
        workspace: Some(true),
        dry_run: true,
        start: Some("v1.0.0".to_string()),
        base: Some("main".to_string()),
        import_map: Some("import_map.json".to_string()),
        release_notes: Some("Releases.md".to_string()),
        config: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_config() {
  let r = flags_from_vec(svec![
    "ende",
    "bump-version",
    "patch",
    "--config",
    "package.json",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Patch),
        config: Some("package.json".to_string()),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec![
    "ende",
    "bump-version",
    "-c",
    "package.json",
    "patch",
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Patch),
        config: Some("package.json".to_string()),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn bump_version_no_workspace() {
  let r =
    flags_from_vec(svec!["ende", "bump-version", "patch", "--no-workspace"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::BumpVersion(VersionFlags {
        increment: Some(VersionIncrement::Patch),
        workspace: Some(false),
        ..Default::default()
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn why_package() {
  let r = flags_from_vec(svec!["ende", "why", "express"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Why(WhyFlags {
        package: "express".to_string(),
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn why_package_with_version() {
  let r = flags_from_vec(svec!["ende", "why", "express@4.18.2"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Why(WhyFlags {
        package: "express@4.18.2".to_string(),
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn why_scoped_package() {
  let r = flags_from_vec(svec!["ende", "why", "@scope/pkg"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Why(WhyFlags {
        package: "@scope/pkg".to_string(),
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn why_scoped_package_with_version() {
  let r = flags_from_vec(svec!["ende", "why", "@scope/pkg@1.0.0"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Why(WhyFlags {
        package: "@scope/pkg@1.0.0".to_string(),
        output: OutputFormat::Human,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn why_missing_package() {
  let r = flags_from_vec(svec!["ende", "why"]);
  assert!(r.is_err());
}

#[test]
fn grants() {
  let r = flags_from_vec(svec!["ende", "grants", "main.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Grants(GrantsFlags {
        files: svec!["main.ts"],
        json: false,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn grants_json_permissions_and_config() {
  let r = flags_from_vec(svec![
    "ende",
    "grants",
    "--json",
    "--allow-read=./data",
    "--allow-net",
    "--config",
    "ende.jsonc",
    "--no-lock",
    "main.ts",
    "other.ts"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Grants(GrantsFlags {
        files: svec!["main.ts", "other.ts"],
        json: true,
      }),
      permissions: PermissionFlags {
        allow_read: Some(svec!["./data"]),
        allow_net: Some(vec![]),
        ..Default::default()
      },
      config_flag: ConfigFlag::Path("ende.jsonc".to_owned()),
      no_lock: true,
      ..Flags::default()
    }
  );

  let r = flags_from_vec(svec!["ende", "grants", "-A", "main.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Grants(GrantsFlags {
        files: svec!["main.ts"],
        json: false,
      }),
      permissions: PermissionFlags {
        allow_all: true,
        ..Default::default()
      },
      ..Flags::default()
    }
  );
}

// (Ende only.) `ende audit` is the old name of `ende grants`.
#[test]
fn audit_is_an_alias_of_grants() {
  let r = flags_from_vec(svec!["ende", "audit", "--json", "main.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Grants(GrantsFlags {
        files: svec!["main.ts"],
        json: true,
      }),
      ..Flags::default()
    }
  );
}

// (Ende only.) A flag before any subcommand is reported as such, not read as
// the name of a script: the list of subcommands is the parser's own.
// (Ende only.) A path to a script named like a subcommand is a script.
#[test]
fn a_path_named_like_a_subcommand_runs_as_a_script() {
  let r = flags_from_vec(svec!["ende", "-A", "./grants"]);
  let flags = r.unwrap();
  match flags.subcommand {
    EndeSubcommand::Run(run) => assert_eq!(run.script, "./grants"),
    other => panic!("{other:?}"),
  }
  assert!(flags.permissions.allow_all);
}

#[test]
fn flag_before_every_subcommand() {
  for command in crate::defs::ENDE_ROOT.subcommands {
    let r = flags_from_vec(svec!["ende", "--allow-net", command.name]);
    let err = r.unwrap_err().to_string();
    assert!(
      err.starts_with("error: unexpected argument '--allow-net' found"),
      "ende --allow-net {}: {err}",
      command.name
    );
  }
}

#[test]
fn grants_needs_an_entry_module() {
  let r = flags_from_vec(svec!["ende", "grants"]);
  assert!(r.is_err());
}

#[test]
fn transpile_single_file() {
  let r = flags_from_vec(svec!["ende", "transpile", "main.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts"],
        output: None,
        output_dir: None,
        declaration: false,
        source_map: SourceMapMode::None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_multiple_files() {
  let r = flags_from_vec(svec!["ende", "transpile", "main.ts", "helpers.ts"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts", "helpers.ts"],
        output: None,
        output_dir: None,
        declaration: false,
        source_map: SourceMapMode::None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_with_output() {
  let r = flags_from_vec(svec!["ende", "transpile", "main.ts", "-o", "out.js"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts"],
        output: Some("out.js".to_string()),
        output_dir: None,
        declaration: false,
        source_map: SourceMapMode::None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_with_outdir() {
  let r =
    flags_from_vec(svec!["ende", "transpile", "main.ts", "--outdir", "dist"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts"],
        output: None,
        output_dir: Some("dist".to_string()),
        declaration: false,
        source_map: SourceMapMode::None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_with_source_map_inline() {
  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "main.ts",
    "--source-map",
    "inline"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts"],
        output: None,
        output_dir: None,
        declaration: false,
        source_map: SourceMapMode::Inline,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_with_source_map_separate() {
  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "main.ts",
    "--source-map",
    "separate"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts"],
        output: None,
        output_dir: None,
        declaration: false,
        source_map: SourceMapMode::Separate,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_with_declaration() {
  let r =
    flags_from_vec(svec!["ende", "transpile", "main.ts", "--declaration"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts"],
        output: None,
        output_dir: None,
        declaration: true,
        source_map: SourceMapMode::None,
      }),
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_with_check() {
  let r = flags_from_vec(svec!["ende", "transpile", "main.ts", "--check"]);
  assert_eq!(r.unwrap().type_check_mode, TypeCheckMode::Local);

  let r = flags_from_vec(svec!["ende", "transpile", "main.ts", "--check=all"]);
  assert_eq!(r.unwrap().type_check_mode, TypeCheckMode::All);

  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "main.ts",
    "--declaration",
    "--check=all"
  ]);
  assert_eq!(r.unwrap().type_check_mode, TypeCheckMode::All);
}

#[test]
fn transpile_declaration_with_no_check() {
  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "main.ts",
    "--declaration",
    "--no-check"
  ]);
  assert_eq!(r.unwrap().type_check_mode, TypeCheckMode::None);

  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "main.ts",
    "--declaration",
    "--no-check=remote"
  ]);
  assert_eq!(r.unwrap().type_check_mode, TypeCheckMode::Local);
}

#[test]
fn transpile_check_conflicts_with_no_check() {
  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "main.ts",
    "--check",
    "--no-check"
  ]);
  assert!(r.is_err());
}

#[test]
fn transpile_all_flags() {
  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "main.ts",
    "-o",
    "out.js",
    "--source-map",
    "separate",
    "--declaration"
  ]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Transpile(TranspileFlags {
        files: svec!["main.ts"],
        output: Some("out.js".to_string()),
        output_dir: None,
        declaration: true,
        source_map: SourceMapMode::Separate,
      }),
      type_check_mode: TypeCheckMode::Local,
      ..Flags::default()
    }
  );
}

#[test]
fn transpile_compile_args() {
  let flags = flags_from_vec(svec![
    "ende",
    "transpile",
    "--config=ende.jsonc",
    "--import-map=import_map.json",
    "--no-remote",
    "--vendor",
    "--reload",
    "--lock=ende.lock",
    "--frozen",
    "--cert=example.crt",
    "--unsafely-ignore-certificate-errors=example.com",
    "--minimum-dependency-age=0",
    "--check",
    "main.ts"
  ])
  .unwrap();
  assert_eq!(flags.config_flag, ConfigFlag::Path("ende.jsonc".to_owned()));
  assert_eq!(flags.import_map_path, Some("import_map.json".to_owned()));
  assert!(flags.no_remote);
  assert_eq!(flags.vendor, Some(true));
  assert!(flags.reload);
  assert_eq!(flags.lock, Some("ende.lock".to_owned()));
  assert_eq!(flags.frozen_lockfile, Some(true));
  assert_eq!(flags.ca_data, Some(CaData::File("example.crt".to_owned())));
  assert_eq!(
    flags.unsafely_ignore_certificate_errors,
    Some(vec!["example.com".to_owned()])
  );
  assert_eq!(
    flags.minimum_dependency_age,
    Some(NewestDependencyDate::Disabled)
  );
  assert_eq!(flags.type_check_mode, TypeCheckMode::Local);

  let flags = flags_from_vec(svec![
    "ende",
    "transpile",
    "--no-config",
    "--no-lock",
    "main.ts"
  ])
  .unwrap();
  assert_eq!(flags.config_flag, ConfigFlag::Disabled);
  assert!(flags.no_lock);
}

#[test]
fn transpile_import_permissions() {
  let flags = flags_from_vec(svec![
    "ende",
    "transpile",
    "--allow-import=example.com,localhost:4545",
    "--deny-import=example.org",
    "--check",
    "main.ts"
  ])
  .unwrap();
  assert_eq!(
    flags.permissions,
    PermissionFlags {
      allow_import: Some(svec!["example.com", "localhost:4545"]),
      deny_import: Some(svec!["example.org"]),
      ..Default::default()
    }
  );

  let flags =
    flags_from_vec(svec!["ende", "transpile", "-I", "--check", "main.ts"])
      .unwrap();
  assert_eq!(flags.permissions.allow_import, Some(vec![]));

  let r = flags_from_vec(svec![
    "ende",
    "transpile",
    "--allow-import=https://example.com",
    "main.ts"
  ]);
  assert_eq!(
    r.unwrap_err().to_string(),
    "error: invalid value 'https://example.com': URLs are not supported, only domains and IPs"
  );
}

// ---------------------------------------------------------------------------
// Tier-1 functionality-parity tests: flags that existed in clap but were
// missing/unreachable in the new parser (see the parity audit).
// ---------------------------------------------------------------------------

#[test]
fn tier1_test_sanitize_and_snapshot_flags() {
  let flags = flags_from_vec(svec![
    "ende",
    "test",
    "--sanitize-ops",
    "--sanitize-resources",
    "--coverage=cov",
    "--coverage-threshold=80",
    "--update-snapshots"
  ])
  .unwrap();
  let EndeSubcommand::Test(t) = flags.subcommand else {
    unreachable!()
  };
  assert!(t.sanitize_ops);
  assert!(t.sanitize_resources);
  assert_eq!(t.coverage_threshold, Some(80));
  assert!(t.update_snapshots);

  // -u is short for --update-snapshots.
  let flags = flags_from_vec(svec!["ende", "test", "-u"]).unwrap();
  assert!(
    matches!(flags.subcommand, EndeSubcommand::Test(t) if t.update_snapshots)
  );

  // --coverage-threshold requires --coverage.
  assert!(
    flags_from_vec(svec!["ende", "test", "--coverage-threshold=80"]).is_err()
  );
}

#[test]
fn tier1_compile_flags() {
  let flags =
    flags_from_vec(svec!["ende", "compile", "--app-name=MyApp", "main.ts"])
      .unwrap();
  let EndeSubcommand::Compile(c) = flags.subcommand else {
    unreachable!()
  };
  assert_eq!(c.app_name, Some("MyApp".to_string()));
}

#[test]
fn preload_flag_test() {
  let flags =
    flags_from_vec(svec!["ende", "run", "--preload", "preload.js", "main.ts"])
      .unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "main.ts".into(),
        ..Default::default()
      }),
      preload: svec!["preload.js"],
      code_cache_enabled: true,
      ..Default::default()
    }
  );

  let flags =
    flags_from_vec(svec!["ende", "run", "--preload", "data:,()", "main.ts"])
      .unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Run(RunFlags {
        script: "main.ts".into(),
        ..Default::default()
      }),
      preload: svec!["data:,()"],
      code_cache_enabled: true,
      ..Default::default()
    }
  );

  let flags = flags_from_vec(svec![
    "ende",
    "compile",
    "--preload",
    "p1.js",
    "--preload",
    "./p2.js",
    "main.ts"
  ])
  .unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Compile(CompileFlags {
        source_file: "main.ts".into(),
        output: None,
        args: vec![],
        target: None,
        no_terminal: false,
        icon: None,
        include: Default::default(),
        exclude: Default::default(),
        eszip: false,
        self_extracting: false,
        app_name: None,
        engine: Default::default(),
      }),
      type_check_mode: TypeCheckMode::Local,
      preload: svec!["p1.js", "./p2.js"],
      code_cache_enabled: true,
      ..Default::default()
    }
  );

  let flags = flags_from_vec(svec![
    "ende",
    "test",
    "--preload",
    "p1.js",
    "--preload",
    "./p2.js",
  ])
  .unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Test(TestFlags::default()),
      preload: svec!["p1.js", "./p2.js"],
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: false,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      ..Default::default()
    }
  );

  let flags = flags_from_vec(svec![
    "ende",
    "bench",
    "--preload",
    "p1.js",
    "--preload",
    "./p2.js",
  ])
  .unwrap();
  assert_eq!(
    flags,
    Flags {
      subcommand: EndeSubcommand::Bench(BenchFlags::default()),
      preload: svec!["p1.js", "./p2.js"],
      type_check_mode: TypeCheckMode::Local,
      code_cache_enabled: false,
      permissions: PermissionFlags {
        no_prompt: true,
        ..Default::default()
      },
      ..Default::default()
    }
  );
}

#[test]
fn npm_subcommands_removed() {
  for name in ["approve-scripts", "approve-builds", "pack"] {
    let err = flags_from_vec(svec!["ende", name]).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::UnknownSubcommand, "{name}");
    assert_eq!(err.message, format!("unknown command '{name}'"));
    assert_eq!(
      err.suggestion,
      Some(format!("`ende {name}` is not supported in Ende"))
    );
  }
}

#[test]
fn npm_flags_removed() {
  let removed = [
    svec!["ende", "run", "--node-modules-dir", "main.ts"],
    svec!["ende", "run", "--node-modules-dir=auto", "main.ts"],
    svec!["ende", "test", "--node-modules-linker=hoisted"],
    svec!["ende", "install", "--allow-scripts"],
    svec!["ende", "x", "--ignore-scripts", "cowsay"],
    svec!["ende", "run", "--conditions=development", "main.ts"],
    svec!["ende", "run", "--import=setup.ts", "main.ts"],
    svec!["ende", "run", "--require=setup.cjs", "main.ts"],
    svec!["ende", "compile", "--exclude-unused-npm", "main.ts"],
    svec!["ende", "create", "--npm", "vite"],
    svec!["ende", "add", "--package-json", "npm:chalk"],
    svec!["ende", "remove", "--package-json", "chalk"],
    svec!["ende", "task", "--node-modules-dir", "dev"],
    svec!["ende", "cache", "--node-modules-dir", "main.ts"],
    svec!["ende", "check", "--node-modules-dir", "main.ts"],
    svec!["ende", "bench", "--node-modules-dir"],
    svec!["ende", "run", "--unstable-bare-node-builtins", "main.ts"],
    svec!["ende", "run", "--unstable-byonm", "main.ts"],
    svec!["ende", "run", "--unstable-detect-cjs", "main.ts"],
    svec!["ende", "run", "--unstable-npm-lazy-caching", "main.ts"],
    svec!["ende", "run", "--no-npm", "main.ts"],
    svec!["ende", "info", "--no-npm"],
    svec!["ende", "test", "--no-npm"],
    svec!["ende", "doc", "--no-npm", "mod.ts"],
    svec!["ende", "add", "--npm", "chalk"],
    svec!["ende", "add", "--jsr", "@std/fs"],
    svec!["ende", "install", "--npm", "chalk"],
    svec!["ende", "install", "--jsr", "@std/fs"],
    svec!["ende", "init", "--npm", "vite"],
    svec!["ende", "add", "--dev", "jsr:@std/fs"],
    svec!["ende", "add", "-D", "jsr:@std/fs"],
    svec!["ende", "add", "--save-optional", "jsr:@std/fs"],
    svec!["ende", "install", "--dev", "jsr:@std/fs"],
    svec!["ende", "install", "-O", "jsr:@std/fs"],
    svec!["ende", "install", "--prod"],
    svec!["ende", "install", "--production"],
    svec!["ende", "install", "--prod", "--skip-types"],
    svec!["ende", "install", "--os", "linux", "--arch", "arm64"],
    svec!["ende", "ci", "--prod"],
    svec!["ende", "list", "--prod"],
    svec!["ende", "list", "--dev"],
  ];
  for args in removed {
    assert!(
      flags_from_vec(args.clone()).is_err(),
      "expected error for {args:?}"
    );
  }
}

#[test]
fn preload_flag_kept() {
  // `--preload` is a general Ende feature (unlike Node's `--import` /
  // `--require` spellings, which are rejected above).
  let flags =
    flags_from_vec(svec!["ende", "run", "--preload=setup.ts", "main.ts"])
      .unwrap();
  assert_eq!(flags.preload, svec!["setup.ts"]);
}

#[test]
fn compile_bundle_flags_removed() {
  assert!(
    flags_from_vec(svec!["ende", "compile", "--bundle", "main.ts"]).is_err()
  );
  assert!(
    flags_from_vec(svec!["ende", "compile", "--minify", "main.ts"]).is_err()
  );
}

#[test]
fn tier1_check_flags() {
  let flags =
    flags_from_vec(svec!["ende", "check", "--no-code-cache", "main.ts"])
      .unwrap();
  assert!(!flags.code_cache_enabled);

  let flags =
    flags_from_vec(svec!["ende", "check", "--watch", "main.ts"]).unwrap();
  assert!(flags.watch.is_some());
}

#[test]
fn tier1_serve_open_hmr() {
  let flags =
    flags_from_vec(svec!["ende", "serve", "--open", "main.ts"]).unwrap();
  assert!(matches!(&flags.subcommand, EndeSubcommand::Serve(s) if s.open_site));

  // serve uses `--watch-hmr` (alias `--unstable-hmr`), not `--hmr`.
  for flag in ["--watch-hmr", "--unstable-hmr"] {
    let flags =
      flags_from_vec(svec!["ende", "serve", flag, "main.ts"]).unwrap();
    assert!(flags.watch.map(|w| w.hmr).unwrap_or(false));
  }
}

#[test]
fn tier1_why_lock_flags() {
  let flags = flags_from_vec(svec!["ende", "why", "--no-lock", "foo"]).unwrap();
  assert!(matches!(&flags.subcommand, EndeSubcommand::Why(_)));
  assert!(flags.no_lock);
}

#[test]
fn tier1_upgrade_x_env_file() {
  let flags = flags_from_vec(svec![
    "ende",
    "upgrade",
    "--unsafely-ignore-certificate-errors=example.com"
  ])
  .unwrap();
  assert_eq!(
    flags.unsafely_ignore_certificate_errors,
    Some(svec!["example.com"])
  );

  let flags =
    flags_from_vec(svec!["ende", "x", "--package=npm:foo", "bar"]).unwrap();
  assert!(matches!(
    flags.subcommand,
    EndeSubcommand::X(XFlags {
      kind: XFlagsKind::Command(c),
    }) if c.package == Some("npm:foo".to_string()) && c.command == "bar"
  ));

  for sub in ["outdated", "update", "publish"] {
    let flags = flags_from_vec(svec!["ende", sub, "--env-file=.env"]).unwrap();
    assert_eq!(flags.env_file, Some(svec![".env"]));
  }
}

#[test]
fn tier1_desktop_flags() {
  let flags = flags_from_vec(svec![
    "ende",
    "desktop",
    "--output=MyApp.app",
    "--target=x86_64-unknown-linux-gnu",
    "--icon=icon.png",
    "--hmr",
    "--all-targets",
    "--backend=cef",
    "--include=extra.ts",
    "--exclude=skip.ts",
    "--compress=zstd",
    "--allow-read",
    "main.ts"
  ])
  .unwrap();
  assert_eq!(flags.type_check_mode, TypeCheckMode::Local);
  assert_eq!(flags.permissions.allow_read, Some(vec![]));
  let EndeSubcommand::Desktop(d) = flags.subcommand else {
    unreachable!()
  };
  assert_eq!(d.output, Some("MyApp.app".to_string()));
  assert_eq!(d.target, Some("x86_64-unknown-linux-gnu".to_string()));
  assert_eq!(d.icon, Some(IconConfig::Single("icon.png".to_string())));
  assert!(d.hmr);
  assert!(d.all_targets);
  assert_eq!(d.backend, Some("cef".to_string()));
  assert_eq!(d.compress, Some("zstd".to_string()));
  assert_eq!(d.include, svec!["extra.ts"]);
  assert_eq!(d.exclude, svec!["skip.ts"]);
  assert_eq!(d.source_file, "main.ts");

  // Bare `ende desktop` defaults the entrypoint to ".".
  let flags = flags_from_vec(svec!["ende", "desktop"]).unwrap();
  assert!(
    matches!(flags.subcommand, EndeSubcommand::Desktop(d) if d.source_file == ".")
  );
}

// ---------------------------------------------------------------------------
// Tier-2 value-validation parity: bad values now error at parse time instead
// of being silently accepted/coerced (mirrors clap's value_parser).
// ---------------------------------------------------------------------------

#[test]
fn tier2_choice_validation() {
  // Each of these passes an invalid value for a choice-restricted flag.
  let bad = [
    svec!["ende", "test", "--reporter=bogus"],
    svec!["ende", "fmt", "--prose-wrap=bogus", "x.md"],
    svec!["ende", "fmt", "--ext=bogus", "x"],
    svec!["ende", "run", "--ext=bogus", "x.ts"],
    svec!["ende", "compile", "--target=bogus", "x.ts"],
    svec!["ende", "desktop", "--backend=bogus", "x.ts"],
    svec!["ende", "desktop", "--compress=bogus", "x.ts"],
    svec!["ende", "transpile", "--source-map=bogus", "x.ts"],
    svec!["ende", "completions", "bogus"],
    svec!["ende", "--log-level=bogus", "run", "x.ts"],
  ];
  for args in bad {
    assert!(
      flags_from_vec(args.clone()).is_err(),
      "expected error for {args:?}"
    );
  }
}

#[test]
fn tier2_numeric_validation() {
  let bad = [
    svec!["ende", "run", "--seed=abc", "x.ts"],
    svec!["ende", "serve", "--port=abc", "x.ts"],
    svec!["ende", "serve", "--port=99999", "x.ts"],
    svec!["ende", "list", "--depth=abc"],
    svec!["ende", "test", "--retry=abc"],
    svec!["ende", "test", "--shuffle=abc"],
    svec!["ende", "test", "--coverage=cov", "--coverage-threshold=101"],
    svec!["ende", "fmt", "--line-width=0", "x.ts"],
    svec!["ende", "fmt", "--indent-width=0", "x.ts"],
    svec!["ende", "test", "--fail-fast=0"],
  ];
  for args in bad {
    assert!(
      flags_from_vec(args.clone()).is_err(),
      "expected error for {args:?}"
    );
  }

  // Valid numeric values still parse.
  assert!(
    flags_from_vec(svec!["ende", "serve", "--port=8080", "x.ts"]).is_ok()
  );
  assert!(
    flags_from_vec(svec![
      "ende",
      "test",
      "--coverage=cov",
      "--coverage-threshold=100"
    ])
    .is_ok()
  );
}

#[test]
fn tier2_bool_validation() {
  let bad = [
    svec!["ende", "fmt", "--use-tabs=maybe", "x.ts"],
    svec!["ende", "fmt", "--single-quote=maybe", "x.ts"],
    svec!["ende", "run", "--vendor=maybe", "x.ts"],
    svec!["ende", "run", "--frozen=maybe", "x.ts"],
  ];
  for args in bad {
    assert!(
      flags_from_vec(args.clone()).is_err(),
      "expected error for {args:?}"
    );
  }
  // Bare boolean-ish flags (no value) remain valid.
  assert!(flags_from_vec(svec!["ende", "fmt", "--use-tabs", "x.ts"]).is_ok());
}

#[test]
fn tier2_location_strips_credentials() {
  let flags = flags_from_vec(svec![
    "ende",
    "run",
    "--location",
    "https://u:p@example.com/",
    "x.ts"
  ])
  .unwrap();
  let loc = flags.location.unwrap();
  assert_eq!(loc.username(), "");
  assert_eq!(loc.password(), None);
  assert_eq!(loc.host_str(), Some("example.com"));
}

// ---------------------------------------------------------------------------
// Tier-3 parity: conflicts, requires, and aliases that clap enforced/accepted.
// ---------------------------------------------------------------------------

#[test]
fn tier3_aliases() {
  // These previously-missing aliases/short flags now parse.
  let ok = [
    svec!["ende", "run", "--importmap=im.json", "x.ts"],
    svec!["ende", "run", "--unsafe-proto", "x.ts"],
    svec!["ende", "fmt", "--options-use-tabs", "x.ts"],
  ];
  for args in ok {
    assert!(
      flags_from_vec(args.clone()).is_ok(),
      "expected ok for {args:?}"
    );
  }
}

#[test]
fn tier3_conflicts() {
  let bad = [
    svec!["ende", "doc", "--html", "--json", "x.ts"],
    svec!["ende", "doc", "--filter=x", "--json", "x.ts"],
    svec!["ende", "run", "--coverage=c", "--inspect", "x.ts"],
    svec!["ende", "test", "--watch", "--no-run"],
    svec!["ende", "lint", "--rules-include=x", "--rules"],
    svec!["ende", "outdated", "--latest", "--compatible"],
    svec!["ende", "transpile", "--output=o", "--outdir=d", "x.ts"],
    svec!["ende", "x", "--install-alias=dx", "script.ts"],
    svec!["ende", "bump-version", "-c", "cfg", "--workspace"],
  ];
  for args in bad {
    assert!(
      flags_from_vec(args.clone()).is_err(),
      "expected conflict error for {args:?}"
    );
  }
}

#[test]
fn tier3_requires() {
  let bad = [
    // fmt --fail-fast requires --check
    svec!["ende", "fmt", "--fail-fast", "x.ts"],
    // doc html-only decorations require --html
    svec!["ende", "doc", "--category-docs=c", "x.ts"],
    // outdated --interactive requires --update
    svec!["ende", "outdated", "--interactive"],
    // coverage --output requires --lcov
    svec!["ende", "coverage", "--output=o", "cov"],
    // install --name requires --global
    svec!["ende", "install", "--name", "foo", "pkg"],
  ];
  for args in bad {
    assert!(
      flags_from_vec(args.clone()).is_err(),
      "expected requires error for {args:?}"
    );
  }
  // The dependency satisfied → ok.
  assert!(
    flags_from_vec(svec!["ende", "fmt", "--fail-fast", "--check", "x.ts"])
      .is_ok()
  );
  assert!(
    flags_from_vec(svec![
      "ende", "install", "--global", "--name", "foo", "pkg"
    ])
    .is_ok()
  );
}

// ---------------------------------------------------------------------------
// PR5 cutover: link / unlink subcommands (newly wired into the parser).
// ---------------------------------------------------------------------------

#[test]
fn link_subcommand() {
  let flags =
    flags_from_vec(svec!["ende", "link", "../a", "../b", "--lockfile-only"])
      .unwrap();
  assert_eq!(
    flags.subcommand,
    EndeSubcommand::Link(LinkFlags {
      paths: svec!["../a", "../b"],
      lockfile_only: true,
    })
  );

  // lock args flow through to the top-level flags.
  let flags =
    flags_from_vec(svec!["ende", "link", "../a", "--frozen"]).unwrap();
  assert_eq!(flags.frozen_lockfile, Some(true));
  assert!(matches!(
    flags.subcommand,
    EndeSubcommand::Link(LinkFlags {
      lockfile_only: false,
      ..
    })
  ));

  // at least one path is required.
  assert!(flags_from_vec(svec!["ende", "link"]).is_err());
}

#[test]
fn unlink_subcommand() {
  let flags =
    flags_from_vec(svec!["ende", "unlink", "@scope/name", "../c"]).unwrap();
  assert_eq!(
    flags.subcommand,
    EndeSubcommand::Unlink(UnlinkFlags {
      names_or_paths: svec!["@scope/name", "../c"],
      lockfile_only: false,
    })
  );

  assert!(flags_from_vec(svec!["ende", "unlink"]).is_err());
}

#[test]
fn eval_double_dash_stripped() {
  // Unlike run/task, `ende eval` strips the `--` separator from argv
  // (clap plain trailing-var-arg, not `.last(true)`).
  let flags =
    flags_from_vec(svec!["ende", "eval", "console.log(1)", "--", "a&b"])
      .unwrap();
  assert_eq!(flags.argv, svec!["a&b"]);

  // run keeps it, for contrast.
  let flags =
    flags_from_vec(svec!["ende", "run", "x.ts", "--", "a&b"]).unwrap();
  assert_eq!(flags.argv, svec!["--", "a&b"]);
}

#[test]
fn double_dash_before_entrypoint() {
  // A `--` before the first positional makes the entrypoint literal
  // (it may start with a hyphen) instead of starting trailing args.
  let flags = flags_from_vec(svec!["ende", "run", "--", "-x.ts", "a"]).unwrap();
  assert_eq!(
    flags.subcommand,
    EndeSubcommand::Run(RunFlags::new_default("-x.ts".to_string()))
  );
  assert_eq!(flags.argv, svec!["a"]);

  // Bare form without the `run` subcommand.
  let flags = flags_from_vec(svec!["ende", "--", "-x.ts", "a"]).unwrap();
  assert_eq!(
    flags.subcommand,
    EndeSubcommand::Run(RunFlags {
      bare: true,
      ..RunFlags::new_default("-x.ts".to_string())
    })
  );
  assert_eq!(flags.argv, svec!["a"]);

  let flags = flags_from_vec(svec!["ende", "eval", "--", "-1"]).unwrap();
  assert!(
    matches!(flags.subcommand, EndeSubcommand::Eval(e) if e.code == "-1")
  );

  let flags =
    flags_from_vec(svec!["ende", "task", "--", "build", "hello"]).unwrap();
  assert!(
    matches!(flags.subcommand, EndeSubcommand::Task(t) if t.task.as_deref() == Some("build"))
  );
  assert_eq!(flags.argv, svec!["hello"]);

  // test/bench mirror clap's `.last(true)`: args after `--` are script
  // args, never files — even when no files were given before the `--`.
  let flags = flags_from_vec(svec!["ende", "test", "--", "arg1"]).unwrap();
  assert!(
    matches!(&flags.subcommand, EndeSubcommand::Test(t) if t.files.include.is_empty())
  );
  assert_eq!(flags.argv, svec!["arg1"]);

  // create's package is only recognized before the `--` (clap `.last(true)`
  // took everything after it as package args), so this stays an error.
  assert!(flags_from_vec(svec!["ende", "create", "--", "npm:vite"]).is_err());

  // `--` before the first positional of init still routes everything into
  // its trailing positional and strips a second `--` (unchanged behavior).
  let flags = flags_from_vec(svec![
    "ende",
    "init",
    "--jsr",
    "--",
    "@scope/init",
    "--",
    "--serve"
  ])
  .unwrap();
  assert_eq!(
    flags.subcommand,
    EndeSubcommand::Init(InitFlags {
      package: Some("jsr:@scope/init".to_string()),
      package_args: svec!["--serve"],
      dir: None,
      lib: false,
      serve: false,
      empty: false,
      yes: false,
    })
  );
}

#[test]
fn serve_compile_keep_double_dash() {
  // serve/compile use clap's trailing_var_arg (like run), so they keep `--`.
  let flags =
    flags_from_vec(svec!["ende", "serve", "x.ts", "--", "-a"]).unwrap();
  assert_eq!(flags.argv, svec!["--", "-a"]);

  let flags =
    flags_from_vec(svec!["ende", "compile", "x.ts", "--", "-a"]).unwrap();
  assert!(
    matches!(flags.subcommand, EndeSubcommand::Compile(c) if c.args == svec!["--", "-a"])
  );
}

#[test]
fn upgrade_no_delta() {
  let r = flags_from_vec(svec!["ende", "upgrade", "--no-delta"]);
  assert_eq!(
    r.unwrap(),
    Flags {
      subcommand: EndeSubcommand::Upgrade(UpgradeFlags {
        force: false,
        dry_run: false,
        no_delta: true,
        version: None,
        output: None,
        checksum: None,
        pr: None,
        branch: None,
      }),
      ..Flags::default()
    }
  );
}

#[test]
fn hrtime_flags_are_accepted_as_no_ops() {
  // Removed in Deno 2, but still parsed so we can warn instead of erroring.
  for flag in ["--allow-hrtime", "--deny-hrtime"] {
    let r = flags_from_vec(svec!["ende", "run", flag, "script.ts"]);
    let flags = r.unwrap();
    assert_eq!(
      flags.subcommand,
      EndeSubcommand::Run(RunFlags::new_default("script.ts".to_string()))
    );
  }
}

#[test]
fn deploy_subcommands_removed() {
  for name in ["deploy", "sandbox"] {
    for args in [svec!["ende", name], svec!["ende", name, "--prod"]] {
      let err = flags_from_vec(args).unwrap_err();
      assert_eq!(err.kind, CliErrorKind::UnknownSubcommand, "{name}");
      assert_eq!(err.message, format!("unknown command '{name}'"));
      assert_eq!(
        err.suggestion,
        Some(format!("`ende {name}` is not supported in Ende"))
      );
    }
  }
}

#[test]
fn tunnel_flag_removed() {
  for args in [
    svec!["ende", "run", "--tunnel", "main.ts"],
    svec!["ende", "run", "--connected", "main.ts"],
    svec!["ende", "serve", "--tunnel", "main.ts"],
    svec!["ende", "serve", "-t", "main.ts"],
    svec!["ende", "task", "--tunnel", "dev"],
    svec!["ende", "--tunnel", "main.ts"],
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::UnknownFlag, "{args:?}");
    let flag = args.iter().find(|a| a.starts_with('-')).unwrap();
    assert_eq!(
      err.suggestion,
      Some(format!("`{flag}` is not supported in Ende")),
      "{args:?}"
    );
  }
}

#[test]
fn unstable_kv_flag_removed() {
  for args in [
    svec!["ende", "run", "--unstable-kv", "main.ts"],
    svec!["ende", "compile", "--unstable-kv", "main.ts"],
    svec!["ende", "test", "--unstable-kv"],
    svec!["ende", "--unstable-kv", "main.ts"],
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::UnknownFlag, "{args:?}");
    assert_eq!(err.message, "unexpected argument '--unstable-kv' found");
    // Not the misleading "a similar argument exists: '--unstable-fs'".
    assert_eq!(
      err.suggestion.as_deref(),
      Some("`--unstable-kv` is not supported in Ende"),
      "{args:?}"
    );
  }
}

#[test]
fn install_yes_flag() {
  let flags = flags_from_vec(svec!["ende", "install", "--yes"]).unwrap();
  assert_eq!(
    flags.subcommand,
    EndeSubcommand::Install(InstallFlags::Local(InstallFlagsLocal::TopLevel(
      InstallTopLevelFlags {
        lockfile_only: false,
        yes: true,
      }
    )))
  );
  let flags = flags_from_vec(svec!["ende", "install", "-y"]).unwrap();
  assert!(matches!(
    flags.subcommand,
    EndeSubcommand::Install(InstallFlags::Local(InstallFlagsLocal::TopLevel(
      InstallTopLevelFlags { yes: true, .. }
    )))
  ));
  // With --entrypoint, --yes approves what the entrypoints' graph changes
  // in the isolate pins.
  let flags = flags_from_vec(svec![
    "ende",
    "install",
    "--entrypoint",
    "main.ts",
    "--yes"
  ])
  .unwrap();
  assert_eq!(
    flags.subcommand,
    EndeSubcommand::Install(InstallFlags::Local(
      InstallFlagsLocal::Entrypoints(InstallEntrypointsFlags {
        entrypoints: svec!["main.ts"],
        lockfile_only: false,
        approve: Some(true),
      })
    ))
  );
  // The removed `--dev` isn't answered with "a similar argument exists:
  // '--yes'", which approves extension changes.
  let err =
    flags_from_vec(svec!["ende", "install", "--dev", "jsr:@a/b"]).unwrap_err();
  assert_eq!(
    err.suggestion.as_deref(),
    Some("`--dev` is not supported in Ende")
  );
}

#[test]
fn unstable_tsc7_flag() {
  for args in [
    svec!["ende", "check", "--unstable-tsc7", "main.ts"],
    svec!["ende", "run", "--unstable-tsc7", "main.ts"],
    svec!["ende", "test", "--unstable-tsc7"],
  ] {
    let flags = flags_from_vec(args.clone()).unwrap();
    assert_eq!(flags.unstable_config.features, svec!["tsc7"], "{args:?}");
  }
}

/// Every unstable feature in runtime/features parses as a `--unstable-*`
/// flag and lands in `unstable_config.features`.
#[test]
fn every_unstable_feature_has_a_flag() {
  for feature in ende_runtime::UNSTABLE_FEATURES {
    let flag = format!("--{}", feature.flag_name);
    let flags = flags_from_vec(svec!["ende", "run", flag, "main.ts"])
      .unwrap_or_else(|err| panic!("{flag}: {}", err.message));
    assert!(
      flags
        .unstable_config
        .features
        .iter()
        .any(|f| f == feature.name),
      "{flag}"
    );
  }
}

#[test]
fn bundle_subcommand_removed() {
  let err = flags_from_vec(svec!["ende", "bundle", "main.ts"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownSubcommand);
  assert_eq!(err.message, "unknown command 'bundle'");
}

#[test]
fn unstable_node_globals_flag_removed() {
  let r = flags_from_vec(svec![
    "ende",
    "run",
    "--unstable-node-globals",
    "script.ts"
  ]);
  assert!(r.is_err());
}

#[test]
fn removed_flags_not_supported_tip() {
  for (args, flag) in [
    (
      svec!["ende", "run", "--unstable-bundle", "main.ts"],
      "--unstable-bundle",
    ),
    (
      svec!["ende", "run", "--unstable-byonm", "main.ts"],
      "--unstable-byonm",
    ),
    (
      svec!["ende", "run", "--unstable-bare-node-builtins", "main.ts"],
      "--unstable-bare-node-builtins",
    ),
    (
      svec!["ende", "run", "--unstable-detect-cjs", "main.ts"],
      "--unstable-detect-cjs",
    ),
    (
      svec!["ende", "run", "--unstable-npm-lazy-caching", "main.ts"],
      "--unstable-npm-lazy-caching",
    ),
    (
      svec!["ende", "run", "--unstable-node-globals", "main.ts"],
      "--unstable-node-globals",
    ),
    (
      svec!["ende", "check", "--unstable-tsgo", "main.ts"],
      "--unstable-tsgo",
    ),
    (
      svec!["ende", "--unstable-byonm", "main.ts"],
      "--unstable-byonm",
    ),
    (
      svec!["ende", "run", "--node-modules-dir", "main.ts"],
      "--node-modules-dir",
    ),
    (
      svec!["ende", "run", "--node-modules-dir=auto", "main.ts"],
      "--node-modules-dir",
    ),
    (
      svec!["ende", "test", "--node-modules-linker=hoisted"],
      "--node-modules-linker",
    ),
    (
      svec!["ende", "install", "--allow-scripts"],
      "--allow-scripts",
    ),
    (
      svec!["ende", "x", "--ignore-scripts", "cowsay"],
      "--ignore-scripts",
    ),
    (
      svec!["ende", "run", "--conditions=development", "main.ts"],
      "--conditions",
    ),
    (
      svec!["ende", "run", "--require=setup.cjs", "main.ts"],
      "--require",
    ),
    (
      svec!["ende", "compile", "--exclude-unused-npm", "main.ts"],
      "--exclude-unused-npm",
    ),
    (
      svec!["ende", "add", "--package-json", "jsr:@std/fs"],
      "--package-json",
    ),
    (svec!["ende", "create", "--npm", "vite"], "--npm"),
    (svec!["ende", "add", "--npm", "chalk"], "--npm"),
    (svec!["ende", "run", "--no-npm", "main.ts"], "--no-npm"),
    (svec!["ende", "compile", "--bundle", "main.ts"], "--bundle"),
    (svec!["ende", "compile", "--minify", "main.ts"], "--minify"),
    (svec!["ende", "serve", "-At", "main.ts"], "-t"),
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::UnknownFlag, "{args:?}");
    // `-At` reports the offending short flag on its own.
    let arg = args
      .iter()
      .find(|a| a.starts_with(flag))
      .map_or(flag, |a| a);
    assert_eq!(
      err.message,
      format!("unexpected argument '{arg}' found"),
      "{args:?}"
    );
    assert_eq!(
      err.suggestion,
      Some(format!("`{flag}` is not supported in Ende")),
      "{args:?}"
    );
  }
}

#[test]
fn removed_import_flag_suggests_preload() {
  let err =
    flags_from_vec(svec!["ende", "run", "--import=setup.ts", "main.ts"])
      .unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownFlag);
  assert_eq!(err.message, "unexpected argument '--import=setup.ts' found");
  assert_eq!(
    err.suggestion.as_deref(),
    Some("`--import` is not supported in Ende; use `--preload` instead")
  );
}

#[test]
fn unknown_flags_keep_default_tip() {
  // `-t` was only `ende serve`'s short alias for `--tunnel`.
  let err = flags_from_vec(svec!["ende", "run", "-t", "main.ts"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownFlag);
  assert!(
    !err
      .suggestion
      .as_deref()
      .is_some_and(|s| s.contains("not supported")),
    "{:?}",
    err.suggestion
  );
  // Genuinely unknown flags still get "similar argument" suggestions.
  let err = flags_from_vec(svec!["ende", "run", "--unstable-cro", "main.ts"])
    .unwrap_err();
  assert_eq!(
    err.suggestion.as_deref(),
    Some("a similar argument exists: '--unstable-cron'")
  );
}

#[test]
fn help_sentences_are_separated() {
  // A sentence that ends right before the next one ("stdin.For example")
  // reads as a typo in `ende <cmd> --help`.
  fn run_on_sentence(help: &str) -> Option<&str> {
    let bytes = help.as_bytes();
    for i in 2..bytes.len().saturating_sub(1) {
      if bytes[i] == b'.'
        && bytes[i - 1].is_ascii_lowercase()
        && bytes[i - 2].is_ascii_lowercase()
        && bytes[i + 1].is_ascii_uppercase()
      {
        let rest = &help[i + 1..];
        let word_end = rest
          .find(|c: char| !c.is_ascii_alphabetic())
          .unwrap_or(rest.len());
        if rest[word_end..].starts_with(' ') {
          return Some(&help[i - 2..i + 1 + word_end]);
        }
      }
    }
    None
  }

  fn visit(cmd: &crate::types::CommandDef, found: &mut Vec<String>) {
    let args = cmd
      .args
      .iter()
      .chain(cmd.arg_groups.iter().copied().flatten());
    for arg in args {
      if let Some(text) = run_on_sentence(arg.help) {
        found.push(format!("{} --{}: {text}", cmd.name, arg.name));
      }
    }
    for sub in cmd.subcommands {
      visit(sub, found);
    }
  }

  let mut found = Vec::new();
  visit(&crate::defs::ENDE_ROOT, &mut found);
  assert_eq!(found, Vec::<String>::new());
}

// (Ende only.) Stage 3 of the CLI design fixes: script-facing behaviour.

// A bare word runs as a script only with an extension, a slash or a scheme;
// any other word is an unknown command.
#[test]
fn a_bare_word_is_an_unknown_command() {
  for args in [
    svec!["ende", "nosuchthing"],
    svec!["ende", "-A", "main"],
    svec!["ende", "--quiet", "script", "arg"],
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::UnknownSubcommand, "{args:?}");
  }
}

#[test]
fn an_unknown_command_names_the_file_form() {
  let err = flags_from_vec(svec!["ende", "script"]).unwrap_err();
  assert_eq!(
    err.to_string(),
    "error: unknown command 'script'\n\n  tip: to run a file named 'script', use `ende ./script` or `ende run script`"
  );
}

#[test]
fn an_unknown_command_suggests_a_close_one() {
  let err = flags_from_vec(svec!["ende", "format"]).unwrap_err();
  assert_eq!(
    err.to_string(),
    "error: unknown command 'format'\n\n  tip: a similar command exists: 'fmt'\n  tip: to run a file named 'format', use `ende ./format` or `ende run format`"
  );
  let err = flags_from_vec(svec!["ende", "intall"]).unwrap_err();
  assert!(
    err
      .to_string()
      .contains("tip: some similar commands exist: 'install', 'uninstall'"),
    "{err}"
  );
}

#[test]
fn a_word_that_looks_like_a_path_or_url_is_a_script() {
  for script in [
    "script.ts",
    "fmt.ts",
    "./script",
    "dir/script",
    "../grants",
    ".hidden",
    "http://localhost:4545/run/001_hello.js",
    "jsr:@std/http/file-server",
    "data:application/javascript,console.log(1)",
    "-",
  ] {
    let flags = flags_from_vec(svec!["ende", "-A", script]).unwrap();
    match flags.subcommand {
      EndeSubcommand::Run(run) => assert_eq!(run.script, script),
      other => panic!("{script}: {other:?}"),
    }
  }
}

#[test]
fn every_subcommand_and_alias_is_still_a_subcommand() {
  for command in crate::defs::ENDE_ROOT.subcommands {
    for name in std::iter::once(&command.name).chain(command.aliases) {
      let flags = flags_from_vec(svec!["ende", *name, "--help"]).unwrap();
      assert!(
        matches!(flags.subcommand, EndeSubcommand::Help(_)),
        "ende {name} --help: {:?}",
        flags.subcommand
      );
    }
  }
}

#[test]
fn lock_takes_its_value_only_after_equals() {
  let flags =
    flags_from_vec(svec!["ende", "check", "--lock", "main.ts"]).unwrap();
  assert_eq!(flags.lock, Some("ende.lock".to_string()));
  match flags.subcommand {
    EndeSubcommand::Check(check) => assert_eq!(check.files, svec!["main.ts"]),
    other => panic!("{other:?}"),
  }
  let flags =
    flags_from_vec(svec!["ende", "check", "--lock=my.lock", "main.ts"])
      .unwrap();
  assert_eq!(flags.lock, Some("my.lock".to_string()));
}

#[test]
fn lock_takes_its_value_only_after_equals_on_every_subcommand() {
  fn visit(cmd: &crate::types::CommandDef, found: &mut Vec<String>) {
    let args = cmd
      .args
      .iter()
      .chain(cmd.arg_groups.iter().copied().flatten());
    for arg in args {
      if arg.long == Some("lock") && !arg.require_equals {
        found.push(cmd.name.to_string());
      }
    }
    for sub in cmd.subcommands {
      visit(sub, found);
    }
  }
  let mut found = Vec::new();
  visit(&crate::defs::ENDE_ROOT, &mut found);
  assert_eq!(found, Vec::<String>::new());
}

#[test]
fn eval_needs_code() {
  let err = flags_from_vec(svec!["ende", "eval"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::MissingRequired);
  assert!(err.to_string().contains("Usage: ende eval"), "{err}");
  // Empty code, given explicitly, is still code.
  assert!(flags_from_vec(svec!["ende", "eval", ""]).is_ok());
}

#[test]
fn a_global_install_needs_a_package() {
  for args in [
    svec!["ende", "install", "-g"],
    svec!["ende", "install", "--global", "-A"],
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(err.kind, CliErrorKind::MissingRequired, "{args:?}");
    assert!(err.to_string().contains("Usage: ende install"), "{err}");
  }
}

#[test]
fn a_bare_env_file_is_the_default_one() {
  let flags =
    flags_from_vec(svec!["ende", "run", "--env-file", "main.ts"]).unwrap();
  assert_eq!(flags.env_file, Some(svec![".env"]));
  assert!(flags.env_file_default);
  let flags =
    flags_from_vec(svec!["ende", "run", "--env-file=.env", "main.ts"]).unwrap();
  assert!(!flags.env_file_default);
}

#[test]
fn the_top_level_help_lists_the_exit_codes() {
  let help = crate::help::render_help(&crate::defs::ENDE_ROOT);
  assert!(help.contains("\nExit codes:\n"), "{help}");
  for code in ["  0 ", "  1 ", "  2 ", "  70 ", "  130 "] {
    assert!(help.contains(code), "{code}");
  }
  assert!(help.contains("Ende.exit(n)"), "{help}");
}

// The CLI names the file or task in the tip; it needs the word.
#[test]
fn an_unknown_command_carries_the_word() {
  let err = flags_from_vec(svec!["ende", "build"]).unwrap_err();
  assert_eq!(err.unknown_command.as_deref(), Some("build"));
}

#[test]
fn an_unknown_command_is_compared_lowercased() {
  let err = flags_from_vec(svec!["ende", "FMT"]).unwrap_err();
  assert!(
    err
      .to_string()
      .contains("tip: a similar command exists: 'fmt'"),
    "{err}"
  );
}

#[test]
fn the_tip_quotes_a_word_the_shell_would_split() {
  let err = flags_from_vec(svec!["ende", "hello world"]).unwrap_err();
  assert!(
    err
      .to_string()
      .contains("use `ende './hello world'` or `ende run 'hello world'`"),
    "{err}"
  );
}

#[test]
fn a_word_after_double_dash_is_a_script() {
  let flags = flags_from_vec(svec!["ende", "-A", "--", "foo"]).unwrap();
  match flags.subcommand {
    EndeSubcommand::Run(run) => assert_eq!(run.script, "foo"),
    other => panic!("{other:?}"),
  }
}

#[test]
fn help_for_an_unknown_command_is_an_error() {
  let err = flags_from_vec(svec!["ende", "help", "nosuch"]).unwrap_err();
  assert_eq!(err.kind, CliErrorKind::UnknownSubcommand);
  assert!(
    err
      .to_string()
      .starts_with("error: unknown command 'nosuch'")
  );
  assert!(flags_from_vec(svec!["ende", "help", "fmt"]).is_ok());
  assert!(flags_from_vec(svec!["ende", "help"]).is_ok());
}

#[test]
fn a_bare_npm_package_is_a_usage_error() {
  for args in [
    svec!["ende", "npm:cowsay"],
    svec!["ende", "-A", "npm:cowsay", "hi"],
  ] {
    let err = flags_from_vec(args).unwrap_err();
    assert_eq!(
      err.to_string(),
      "error: npm packages are not supported in Ende (found 'npm:cowsay')."
    );
  }
}

// `--lock old.lock` was the old spelling: say so, rather than read the
// lockfile as a script, a package or a task.
#[test]
fn lock_with_a_lockfile_after_it_names_the_new_spelling() {
  for args in [
    svec!["ende", "run", "--lock", "old.lock", "main.ts"],
    svec!["ende", "--lock", "old.lock", "main.ts"],
    svec!["ende", "install", "--lock", "old.lock"],
    svec!["ende", "task", "--lock", "old.lock", "build"],
    svec!["ende", "check", "--lock", "old.lock", "main.ts"],
  ] {
    let err = flags_from_vec(args.clone()).unwrap_err();
    assert_eq!(
      err.to_string(),
      "error: `--lock` takes its path after `=`: `--lock=old.lock`",
      "{args:?}"
    );
  }
  // a script's own arguments are its own
  assert!(
    flags_from_vec(svec!["ende", "run", "main.ts", "--lock", "old.lock"])
      .is_ok()
  );
  assert!(flags_from_vec(svec!["ende", "run", "--lock", "main.ts"]).is_ok());
}

// Only the word right after a bare `--lock` is its old-style value: a
// lockfile named elsewhere, or after `--`, is the command's own argument.
#[test]
fn a_lockfile_elsewhere_is_not_the_old_lock_spelling() {
  for args in [
    svec!["ende", "x", "--lock", "--yes", "jsr:@t/hello", "out.lock"],
    svec!["ende", "test", "--lock", "a_test.ts", "snap.lock"],
    svec!["ende", "check", "--lock", "args.ts", "b.lock"],
    svec!["ende", "run", "--lock", "--", "x.lock"],
    svec!["ende", "--lock", "--", "x.lock"],
  ] {
    assert!(flags_from_vec(args.clone()).is_ok(), "{args:?}");
  }
}

// FORCE_COLOR wins over NO_COLOR, as in Node; --no-color and ENDE_NO_COLOR
// win over FORCE_COLOR. The help says so.
#[test]
fn the_help_says_which_colour_setting_wins() {
  let description = |name: &str| {
    crate::env_vars::ENV_VARS
      .iter()
      .find(|var| var.name == name)
      .unwrap()
      .description
  };
  assert!(description("NO_COLOR").contains("unless FORCE_COLOR is set"));
  assert!(description("ENDE_NO_COLOR").contains("even with FORCE_COLOR set"));
  assert!(description("FORCE_COLOR").contains("NO_COLOR"));
  let help = crate::defs::ENDE_ROOT
    .all_args()
    .find(|arg| arg.long == Some("no-color"))
    .unwrap()
    .help;
  assert!(help.contains("even with FORCE_COLOR set"), "{help}");
}
