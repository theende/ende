// Copyright 2018-2026 the Deno authors. MIT license.

//! (Ende only.) `ende test --json` (`--reporter=json`): one versioned JSON
//! document on stdout when the run ends. What the tests print goes to
//! stderr, so stdout stays JSON. Files are named by their specifier (a
//! URL), as in `lint --json` and `check --json`. Tests left out by
//! `--filter` or by another test's `only` aren't listed (`summary` counts
//! them); a test listed as `"pending"` didn't get to run (the run was
//! interrupted, or stopped by `--fail-fast`).

use std::io::Write;

use console_static_text::ansi::strip_ansi_codes;
use ende_core::serde_json;
use ende_core::serde_json::Value;
use ende_core::serde_json::json;

use super::fmt::format_test_error;
use super::fmt::to_relative_path_or_remote_url;
use super::*;

const JSON_SCHEMA_VERSION: u8 = 1;

struct JsonTest {
  origin: String,
  only: bool,
  /// The name the filter matches.
  name_for_filter: String,
  name: String,
  specifier: String,
  line: u32,
  status: &'static str,
  duration_ms: u128,
  error: Option<String>,
  steps: Vec<Value>,
}

pub struct JsonTestReporter {
  cwd: Url,
  filter: TestFilter,
  filtered_out: usize,
  used_only: bool,
  failure_format_options: TestFailureFormatOptions,
  tests: IndexMap<usize, JsonTest>,
  uncaught_errors: Vec<Value>,
  interrupted: bool,
  printed: bool,
}

impl JsonTestReporter {
  pub fn new(
    cwd: Url,
    filter: TestFilter,
    failure_format_options: TestFailureFormatOptions,
  ) -> Self {
    Self {
      cwd,
      filter,
      filtered_out: 0,
      used_only: false,
      failure_format_options: TestFailureFormatOptions {
        strip_ascii_color: true,
        ..failure_format_options
      },
      tests: IndexMap::new(),
      uncaught_errors: Vec::new(),
      interrupted: false,
      printed: false,
    }
  }

  fn format_failure(&self, failure: &TestFailure) -> String {
    strip_ansi_codes(&failure.format(&self.failure_format_options)).to_string()
  }

  fn test_entry(&mut self, description: &TestDescription) -> &mut JsonTest {
    // A doc test's name is its file's URL: shorter, as the other reporters
    // show it.
    let name = if description.name.starts_with("file:") {
      to_relative_path_or_remote_url(&self.cwd, &description.name)
    } else {
      description.name.clone()
    };
    self
      .tests
      .entry(description.id)
      .or_insert_with(|| JsonTest {
        origin: description.origin.clone(),
        only: description.only,
        name_for_filter: description.name.clone(),
        name,
        specifier: description.origin.clone(),
        line: description.location.line_number,
        status: "pending",
        duration_ms: 0,
        error: None,
        steps: Vec::new(),
      })
  }

  fn print(&mut self, elapsed: &Duration) -> anyhow::Result<()> {
    if self.printed {
      return Ok(());
    }
    self.printed = true;
    let count =
      |status: &str| self.tests.values().filter(|t| t.status == status).count();
    let failed = count("failed") + count("cancelled") > 0
      || !self.uncaught_errors.is_empty();
    let summary = json!({
      "passed": count("passed"),
      "failed": count("failed"),
      "ignored": count("ignored"),
      "cancelled": count("cancelled"),
      "pending": count("pending"),
      "filteredOut": self.filtered_out,
      "usedOnly": self.used_only,
      "uncaughtErrors": self.uncaught_errors.len(),
      "durationMs": elapsed.as_millis(),
    });
    let tests = self
      .tests
      .values()
      .map(|t| {
        json!({
          "name": t.name,
          "specifier": t.specifier,
          "line": t.line,
          "status": t.status,
          "durationMs": t.duration_ms,
          "error": t.error,
          "steps": t.steps,
        })
      })
      .collect::<Vec<_>>();
    let mut report = json!({
      "version": JSON_SCHEMA_VERSION,
      "ok": !failed && !self.used_only && !self.interrupted,
      "interrupted": self.interrupted,
      "tests": tests,
      "uncaughtErrors": self.uncaught_errors,
      "summary": summary,
    });
    if self.used_only && !failed {
      report["reason"] = json!(
        "A test used the \"only\" option, which fails the run so that it isn't committed by mistake."
      );
    }
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &report)?;
    writeln!(stdout)?;
    stdout.flush()?;
    Ok(())
  }
}

impl TestReporter for JsonTestReporter {
  fn report_register(&mut self, description: &TestDescription) {
    self.test_entry(description);
  }

  /// The tests of `plan.origin` that won't run (left out by the filter, or
  /// by `only`) are dropped, as the runner picks them.
  fn report_plan(&mut self, plan: &TestPlan) {
    self.filtered_out += plan.filtered_out;
    self.used_only |= plan.used_only;
    let mut runs = Vec::new();
    let mut has_only = false;
    for (id, test) in &self.tests {
      if test.origin != plan.origin {
        continue;
      }
      if !self.filter.includes(&test.name_for_filter) {
        continue;
      }
      if has_only && !test.only {
        continue;
      }
      if test.only && !has_only {
        has_only = true;
        runs.clear();
      }
      runs.push(*id);
    }
    self
      .tests
      .retain(|id, test| test.origin != plan.origin || runs.contains(id));
  }

  fn report_wait(&mut self, _description: &TestDescription) {}

  fn report_slow(
    &mut self,
    _description: &TestDescription,
    _elapsed: Duration,
  ) {
  }

  fn report_output(&mut self, output: &[u8]) {
    // The tests' own output; stdout is for the report.
    std::io::stderr().write_all(output).ok();
  }

  fn report_result(
    &mut self,
    description: &TestDescription,
    result: &TestResult,
    elapsed: Duration,
  ) {
    let error = match result {
      TestResult::Failed(failure) => Some(self.format_failure(failure)),
      _ => None,
    };
    let test = self.test_entry(description);
    test.status = match result {
      TestResult::Ok => "passed",
      TestResult::Ignored => "ignored",
      TestResult::Failed(_) => "failed",
      TestResult::Cancelled => "cancelled",
    };
    test.duration_ms = elapsed.as_millis();
    test.error = error;
  }

  fn report_repeat(&mut self, description: &TestDescription, _repetition: u32) {
    // Only the last repetition's steps are kept.
    self.test_entry(description).steps.clear();
  }

  fn report_uncaught_error(&mut self, origin: &str, error: Box<JsError>) {
    let message = strip_ansi_codes(&format_test_error(
      &error,
      &self.failure_format_options,
    ))
    .to_string();
    self.uncaught_errors.push(json!({
      "specifier": origin,
      "error": message,
    }));
  }

  fn report_step_register(&mut self, _description: &TestStepDescription) {}

  fn report_step_wait(&mut self, _description: &TestStepDescription) {}

  fn report_step_result(
    &mut self,
    desc: &TestStepDescription,
    result: &TestStepResult,
    elapsed: Duration,
    tests: &IndexMap<usize, TestDescription>,
    _test_steps: &IndexMap<usize, TestStepDescription>,
  ) {
    let (status, error) = match result {
      TestStepResult::Ok => ("passed", None),
      TestStepResult::Ignored => ("ignored", None),
      TestStepResult::Failed(failure) => {
        ("failed", Some(self.format_failure(failure)))
      }
    };
    let Some(root) = tests.get(&desc.root_id) else {
      return;
    };
    let root = root.clone();
    self.test_entry(&root).steps.push(json!({
      "name": desc.name,
      "level": desc.level,
      "line": desc.location.line_number,
      "status": status,
      "durationMs": elapsed.as_millis(),
      "error": error,
    }));
  }

  fn report_summary(
    &mut self,
    _elapsed: &Duration,
    _tests: &IndexMap<usize, TestDescription>,
    _test_steps: &IndexMap<usize, TestStepDescription>,
  ) {
  }

  fn report_sigint(
    &mut self,
    _tests_pending: &HashSet<usize>,
    _tests: &IndexMap<usize, TestDescription>,
    _test_steps: &IndexMap<usize, TestStepDescription>,
  ) {
    self.interrupted = true;
  }

  fn report_exit(
    &mut self,
    _exit_code: i32,
    _tests_pending: &HashSet<usize>,
    _tests: &IndexMap<usize, TestDescription>,
    _test_steps: &IndexMap<usize, TestStepDescription>,
  ) {
    self.interrupted = true;
  }

  fn report_isolate_exit(&mut self, origin: &str, exit_code: i32) {
    if exit_code != 0 {
      self.uncaught_errors.push(json!({
        "specifier": origin,
        "error": format!("Ende.exit({exit_code}) called outside a test"),
      }));
    }
  }

  fn report_completed(&mut self) {}

  fn flush_report(
    &mut self,
    elapsed: &Duration,
    _tests: &IndexMap<usize, TestDescription>,
    _test_steps: &IndexMap<usize, TestStepDescription>,
  ) -> anyhow::Result<()> {
    self.print(elapsed)
  }
}
