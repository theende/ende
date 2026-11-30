// Copyright 2018-2026 the Deno authors. MIT license.

use test_util as util;
use test_util::test;
use util::assert_contains;
use util::assert_not_contains;

/// The product version, which `cli/lib/version.txt` holds.
fn ende_version() -> String {
  util::root_path()
    .join("cli/lib/version.txt")
    .read_to_string()
    .trim()
    .to_string()
}

/// `ende --version` prints the ChronVer product version, not a crate version.
#[test]
fn version_output_is_chronver() {
  let version = ende_version();
  let is_chronver = |v: &str| {
    let parts = v.split('.').collect::<Vec<_>>();
    matches!(parts.len(), 3 | 4)
      && parts[0].len() == 4
      && parts[1].len() == 2
      && parts[2].len() == 2
      && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
  };
  assert!(is_chronver(&version), "{version}");

  let output = util::ende_cmd().arg("-V").split_output().run();
  output.assert_exit_code(0);
  assert_eq!(output.stdout(), format!("ende {version}\n"));

  let output = util::ende_cmd().arg("--version").split_output().run();
  output.assert_exit_code(0);
  let first_line = output.stdout().lines().next().unwrap().to_string();
  assert!(
    first_line.starts_with(&format!("ende {version} (")),
    "{first_line}"
  );
}

#[test]
fn help_output() {
  let output = util::ende_cmd()
    .current_dir(util::testdata_path())
    .arg("--help")
    .run();

  // (Ende only.) The help wraps, so a description may span lines.
  let stdout = output
    .combined_output()
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");
  let subcommand_descriptions = vec![
    "Run a JavaScript or TypeScript program, or a task",
    "Run a server",
    "Run a task defined in the configuration file",
    "Start an interactive Read-Eval-Print Loop (REPL) for Ende",
    "Evaluate a script from the command line",
    "Add dependencies",
    "Installs dependencies either in the local project or globally to a bin directory",
    "Uninstalls a dependency or an executable script in the installation root's bin directory",
    "Run benchmarks",
    "Type-check the dependencies",
    "Compile the script into a self contained executable",
    "Print coverage reports",
    "Generate and show documentation for a module or built-ins",
    "Format source files",
    "Show info about cache or info related to source file",
    "Lint source files",
    "Initialize a new project",
    "Run tests",
    "Publish the current working directory's package or workspace",
    #[cfg(feature = "upgrade")]
    "Upgrade ende executable to given version",
  ];

  for description in subcommand_descriptions {
    assert_contains!(stdout, description);
  }
  // Removed in Ende.
  assert_not_contains!(stdout.to_lowercase(), "jupyter");
  assert_not_contains!(stdout.to_lowercase(), "deploy");
}

/// `ende --help` and `ende <sub> --help` speak "ende". The only remaining
/// mentions of "deno" are third-party host names, the deprecated `DENO_*`
/// env var note. That note wraps by terminal width, so each of its lines is
/// matched by one of the names it mentions.
#[test]
fn help_output_says_ende() {
  const ALLOWED: &[&str] = &[
    "deno.land",
    "DENO_*",
    "DENO_DIR",
    "DENO_INSTALL_ROOT",
    "DENO_COVERAGE_DIR",
    "DENO_REPL_HISTORY",
    "DENO_AUDIT_PERMISSIONS",
  ];
  for args in [
    &["--help"][..],
    &["--help=full"][..],
    &["run", "--help"][..],
    &["vendor", "--help"][..],
  ] {
    let output = util::ende_cmd()
      .current_dir(util::testdata_path())
      .args_vec(args)
      .run();
    let stdout = output.combined_output();
    assert_contains!(stdout, "Usage: ende");
    for line in stdout.lines() {
      if ALLOWED.iter().any(|allowed| line.contains(allowed)) {
        continue;
      }
      assert!(
        !line.to_lowercase().contains("deno"),
        "`ende {}` help mentions deno: {line}",
        args.join(" ")
      );
    }
  }
}

/// (Ende only.) What a run prints while the flags are still being parsed
/// (an `error:` for a bad flag, the `ende audit` alias warning) follows the
/// colour settings too: `--no-color`, `ENDE_NO_COLOR` and `FORCE_COLOR=0`.
#[test]
fn output_printed_while_parsing_follows_the_colour_settings() {
  // The test harness strips colour from what it captures, so this runs the
  // binary itself.
  let colored = |args: &[&str], envs: &[(&str, &str)]| {
    let dir = util::TempDir::new();
    let mut cmd = std::process::Command::new(util::ende_exe_path().as_path());
    cmd
      .args(args)
      // (Ende only.) Not the user's real folders.
      .env("ENDE_DIR", dir.path().join("cache").as_path())
      .envs(util::scratch_folder_envs(dir.path().as_path()))
      .env_remove("NO_COLOR")
      .env("FORCE_COLOR", "1")
      .env("ENDE_NO_UPDATE_CHECK", "1");
    for (key, value) in envs {
      cmd.env(key, value);
    }
    let output = cmd.output().unwrap();
    String::from_utf8_lossy(&[output.stdout, output.stderr].concat())
      .contains("\x1b[")
  };
  // the baseline: a bad flag is coloured when colour is forced
  assert!(colored(&["--bogus"], &[]));
  assert!(!colored(&["--no-color", "--bogus"], &[]));
  assert!(!colored(&["--bogus"], &[("ENDE_NO_COLOR", "1")]));
  assert!(!colored(&["--bogus"], &[("FORCE_COLOR", "0")]));
  // the `ende audit` alias warning, printed once the subcommand is known
  assert!(colored(&["audit"], &[]));
  assert!(!colored(&["--no-color", "audit"], &[]));
  assert!(!colored(&["audit"], &[("ENDE_NO_COLOR", "1")]));
  assert!(!colored(&["audit"], &[("FORCE_COLOR", "0")]));
}

/// (Ende only.) The early look for `--no-color` can't tell a flag from a
/// flag's value (`--filter --no-color`); the real parse undoes that guess, so
/// colour stays on.
#[test]
fn a_no_color_that_is_a_flags_value_leaves_colour_on() {
  let dir = util::TempDir::new();
  dir.write("t_test.ts", "Ende.test(\"t\", () => {});\n");
  let run = |args: &[&str]| {
    let output = std::process::Command::new(util::ende_exe_path().as_path())
      .args(args)
      .current_dir(dir.path())
      .env_remove("NO_COLOR")
      .env("FORCE_COLOR", "1")
      .env("ENDE_NO_UPDATE_CHECK", "1")
      .env("ENDE_DIR", dir.path().join("cache").as_path())
      // (Ende only.) Not the user's real folders.
      .envs(util::scratch_folder_envs(dir.path().as_path()))
      .output()
      .unwrap();
    String::from_utf8_lossy(&[output.stdout, output.stderr].concat())
      .contains("\x1b[")
  };
  // `--no-color` is the filter's value here, not a flag
  assert!(run(&["test", "--filter", "--no-color", "t_test.ts"]));
  // and as a flag it does turn colour off
  assert!(!run(&["test", "--no-color", "t_test.ts"]));
}
