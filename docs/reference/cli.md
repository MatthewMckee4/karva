<!-- WARNING: This file is auto-generated (cargo dev generate-all). Edit the doc comments in 'crates/karva/src/args.rs' if you want to change anything here. -->

# CLI Reference

## karva

A Python test runner.

<h3 class="cli-reference">Usage</h3>

```
karva <COMMAND>
```

<h3 class="cli-reference">Commands</h3>

<dl class="cli-reference"><dt><a href="#karva-check"><code>karva check</code></a></dt><dd><p>Check a test suite for compatibility issues</p></dd>
<dt><a href="#karva-test"><code>karva test</code></a></dt><dd><p>Run tests</p></dd>
<dt><a href="#karva-mutate"><code>karva mutate</code></a></dt><dd><p>Test the strength of a Python suite with source mutations</p></dd>
<dt><a href="#karva-migrate"><code>karva migrate</code></a></dt><dd><p>Preview or apply safe migrations from pytest APIs to Karva APIs</p></dd>
<dt><a href="#karva-snapshot"><code>karva snapshot</code></a></dt><dd><p>Manage snapshots created by <code>karva.assert_snapshot()</code></p></dd>
<dt><a href="#karva-coverage"><code>karva coverage</code></a></dt><dd><p>Read and report native Karva coverage data</p></dd>
<dt><a href="#karva-cache"><code>karva cache</code></a></dt><dd><p>Manage the karva cache</p></dd>
<dt><a href="#karva-show-config"><code>karva show-config</code></a></dt><dd><p>Print the resolved configuration karva would run with</p></dd>
<dt><a href="#karva-server"><code>karva server</code></a></dt><dd><p>Run the language server</p></dd>
<dt><a href="#karva-version"><code>karva version</code></a></dt><dd><p>Display Karva's version</p></dd>
<dt><a href="#karva-help"><code>karva help</code></a></dt><dd><p>Print this message or the help of the given subcommand(s)</p></dd>
</dl>

## karva check

Check a test suite for compatibility issues

<h3 class="cli-reference">Usage</h3>

```
karva check [OPTIONS] [PATHS]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-check--paths"><a href="#karva-check--paths"><code>PATHS</code></a></dt><dd><p>Files or directories to inspect. Defaults to the current directory</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-check--help"><a href="#karva-check--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-check--pytest"><a href="#karva-check--pytest"><code>--pytest</code></a></dt><dd><p>Check compatibility with pytest conventions</p>
</dd></dl>

## karva test

Run tests

<h3 class="cli-reference">Usage</h3>

```
karva test [OPTIONS] [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-test--paths"><a href="#karva-test--paths"><code>PATHS</code></a></dt><dd><p>List of files, directories, or test functions to test &#91;default: tests if it exists, otherwise the project root&#93;</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-test--benchmark-disable"><a href="#karva-test--benchmark-disable"><code>--benchmark-disable</code></a> <i>benchmark-disable</i></dt><dd><p>Invoke benchmark callables once without warmup, calibration, or sampling</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--color"><a href="#karva-test--color"><code>--color</code></a> <i>color</i></dt><dd><p>Control when colored output is used</p>
<p>Possible values:</p>
<ul>
<li><code>auto</code>:  Display colors if the output goes to an interactive terminal</li>
<li><code>always</code>:  Always display colors</li>
<li><code>never</code>:  Never display colors</li>
</ul></dd><dt id="karva-test--config-file"><a href="#karva-test--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration.</p>
<p>While karva configuration can be included in a <code>pyproject.toml</code> file, it is not allowed in this context.</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-test--cov"><a href="#karva-test--cov"><code>--cov</code></a> <i>source</i></dt><dd><p>Measure code coverage for a source path or importable Python name.</p>
<p>May be passed multiple times to measure several sources. Pass without a value (<code>--cov</code>) to measure the current working directory.</p>
</dd><dt id="karva-test--cov-append"><a href="#karva-test--cov-append"><code>--cov-append</code></a> <i>cov-append</i></dt><dd><p>Add this run to compatible native coverage data instead of replacing it</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--cov-branch"><a href="#karva-test--cov-branch"><code>--cov-branch</code></a></dt><dd><p>Measure branch coverage in addition to line coverage</p>
</dd><dt id="karva-test--cov-context"><a href="#karva-test--cov-context"><code>--cov-context</code></a> <i>context</i></dt><dd><p>Record per-test coverage contexts.</p>
<p>Currently supports <code>test</code>, which records the qualified test name for each line executed while that test is running. Contexts are emitted in JSON coverage reports.</p>
<p>Possible values:</p>
<ul>
<li><code>test</code>:  Record the current test name for each covered line</li>
</ul></dd><dt id="karva-test--cov-fail-under"><a href="#karva-test--cov-fail-under"><code>--cov-fail-under</code></a> <i>percent</i></dt><dd><p>Fail the run if total coverage is below the given percentage.</p>
<p>Accepts any value in <code>0..=100</code> (fractional values such as <code>90.5</code> are allowed). When the reported <code>TOTAL</code> percentage is below the threshold, the test command exits with a non-zero status even if every test passed. Has no effect when tests have already failed.</p>
</dd><dt id="karva-test--cov-include"><a href="#karva-test--cov-include"><code>--cov-include</code></a> <i>glob</i></dt><dd><p>Include only coverage report files whose project-relative path matches this glob.</p>
<p>May be passed multiple times.</p>
</dd><dt id="karva-test--cov-omit"><a href="#karva-test--cov-omit"><code>--cov-omit</code></a> <i>glob</i></dt><dd><p>Exclude coverage report files whose project-relative path matches this glob.</p>
<p>May be passed multiple times.</p>
</dd><dt id="karva-test--cov-report"><a href="#karva-test--cov-report"><code>--cov-report</code></a> <i>type</i></dt><dd><p>Coverage report type.</p>
<p><code>term</code> (default) prints a compact terminal table. <code>term-missing</code> extends it with a <code>Missing</code> column listing the uncovered line numbers per file. <code>xml&#91;:PATH&#93;</code>, <code>json&#91;:PATH&#93;</code>, <code>html&#91;:DIR&#93;</code>, and <code>lcov&#91;:PATH&#93;</code> write reports to disk. May be passed multiple times to render several reports from one analysis. Pass an empty value (<code>--cov-report=</code>) to persist native data only.</p>
</dd><dt id="karva-test--doctest-modules"><a href="#karva-test--doctest-modules"><code>--doctest-modules</code></a> <i>doctest-modules</i></dt><dd><p>Collect examples from module, class, function, and method docstrings</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--durations"><a href="#karva-test--durations"><code>--durations</code></a> <i>n</i></dt><dd><p>Show the N slowest tests after the run completes</p>
</dd><dt id="karva-test--fail-fast"><a href="#karva-test--fail-fast"><code>--fail-fast</code></a> <i>fail-fast</i></dt><dd><p>Stop scheduling new tests after the first failure.</p>
<p>Equivalent to <code>--max-fail=1</code>. Use <code>--no-fail-fast</code> to keep running after failures.</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--fail-slow"><a href="#karva-test--fail-slow"><code>--fail-slow</code></a> <i>seconds</i></dt><dd><p>Duration budget, in seconds, for a test's full lifecycle.</p>
<p>Unlike <code>--timeout</code>, a test is always allowed to finish — including fixture teardown — before being reported as a failure if the total duration exceeded this budget. A test-level <code>@karva.tags.fail_slow</code> decorator overrides the default for that specific test.</p>
<p>Accepts fractional seconds such as <code>--fail-slow=1</code> or <code>--fail-slow=0.25</code>.</p>
</dd><dt id="karva-test--failed-first"><a href="#karva-test--failed-first"><code>--failed-first</code></a>, <code>--ff</code> <i>failed-first</i></dt><dd><p>Run tests that failed in the previous run before other selected tests</p>
<p>May also be set with the <code>KARVA_FAILED_FIRST</code> environment variable.</p><p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--filter"><a href="#karva-test--filter"><code>--filter</code></a>, <code>-E</code> <i>filter-expressions</i></dt><dd><p>Filter tests using a filterset expression.</p>
<p>Predicates: <code>test(&lt;matcher&gt;)</code> matches the fully qualified test name; <code>tag(&lt;matcher&gt;)</code> matches any custom tag on the test.</p>
<p>Matchers: <code>=exact</code>, <code>~substring</code>, <code>/regex/</code>, <code>#glob</code>. The default is substring for <code>test()</code> and exact for <code>tag()</code>. String bodies may be quoted (<code>&quot;...&quot;</code>) to allow spaces or reserved characters.</p>
<p>Operators: <code>&amp;</code> / <code>and</code>, <code>|</code> / <code>or</code>, <code>not</code> / <code>!</code>, and <code>-</code> as shorthand for &quot;and not&quot;. Use parentheses for grouping. <code>and</code> binds tighter than <code>or</code>.</p>
<p>When specified multiple times, a test runs if it matches any of the expressions (OR semantics across flags).</p>
<p>Examples: <code>-E 'tag(slow)'</code>, <code>-E 'test(/^mod::test_login$/)'</code>, <code>-E 'tag(slow) &amp; test(~login)'</code>, <code>-E '(tag(fast) | tag(unit)) - tag(flaky)'</code>.</p>
</dd><dt id="karva-test--final-status-level"><a href="#karva-test--final-status-level"><code>--final-status-level</code></a> <i>level</i></dt><dd><p>Test summary information to display at the end of the run &#91;default: pass&#93;</p>
<p>May also be set with the <code>KARVA_FINAL_STATUS_LEVEL</code> environment variable.</p><p>Possible values:</p>
<ul>
<li><code>none</code>:  Don't display the summary line or any diagnostic blocks</li>
<li><code>fail</code>:  Only display the summary line and diagnostics on failure</li>
<li><code>retry</code>:  Display the summary line plus diagnostics on failure or when any test was retried. The summary line gains a <code>N retried</code> count whenever a retry happened</li>
<li><code>slow</code>:  Same as <code>retry</code> until a slow-test threshold is implemented</li>
<li><code>pass</code>:  Always display the summary line and diagnostics (default)</li>
<li><code>skip</code>:  Same as <code>pass</code> until skip-specific summary lines are emitted</li>
<li><code>all</code>:  Always display every summary status</li>
</ul></dd><dt id="karva-test--fixture-provider"><a href="#karva-test--fixture-provider"><code>--fixture-provider</code></a> <i>module</i></dt><dd><p>Import fixtures from a Python module. Repeat to enable multiple providers</p>
</dd><dt id="karva-test--flaky-result"><a href="#karva-test--flaky-result"><code>--flaky-result</code></a> <i>action</i></dt><dd><p>Whether tests that pass only after a retry should pass or fail the run</p>
<p>May also be set with the <code>KARVA_FLAKY_RESULT</code> environment variable.</p><p>Possible values:</p>
<ul>
<li><code>pass</code>:  A test that passes after retrying does not fail the run</li>
<li><code>fail</code>:  Any test requiring a retry fails the run</li>
</ul></dd><dt id="karva-test--help"><a href="#karva-test--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help (see a summary with '-h')</p>
</dd><dt id="karva-test--last-failed"><a href="#karva-test--last-failed"><code>--last-failed</code></a>, <code>--lf</code></dt><dd><p>Re-run only the tests that failed in the previous run</p>
</dd><dt id="karva-test--max-fail"><a href="#karva-test--max-fail"><code>--max-fail</code></a> <i>n</i></dt><dd><p>Stop scheduling new tests after this many failures.</p>
<p>Accepts a positive integer such as <code>--max-fail=3</code>. <code>--max-fail=1</code> is equivalent to the legacy <code>--fail-fast</code>, and <code>--no-fail-fast</code> clears the limit. When <code>--max-fail</code> is provided alongside <code>--fail-fast</code> or <code>--no-fail-fast</code>, <code>--max-fail</code> takes precedence.</p>
</dd><dt id="karva-test--max-warnings"><a href="#karva-test--max-warnings"><code>--max-warnings</code></a> <i>count</i></dt><dd><p>Fail the completed run if emitted warnings exceed this count. Includes collection, fixture cleanup, and every retry across all workers</p>
</dd><dt id="karva-test--no-cache"><a href="#karva-test--no-cache"><code>--no-cache</code></a> <i>no-cache</i></dt><dd><p>Disable reading the karva cache for test duration history</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--no-capture"><a href="#karva-test--no-capture"><code>--no-capture</code></a></dt><dd><p>Disable output capture and run tests serially.</p>
<p>Lets stdout/stderr from tests flow directly to the terminal, useful when debugging with print statements or interactive debuggers. Implies <code>--show-output</code> and forces a single worker so output from concurrent tests cannot interleave.</p>
</dd><dt id="karva-test--no-cov"><a href="#karva-test--no-cov"><code>--no-cov</code></a></dt><dd><p>Disable coverage measurement for this run.</p>
<p>Overrides any <code>--cov</code> flag and any <code>&#91;coverage&#93; sources</code> configured in <code>karva.toml</code> / <code>pyproject.toml</code>. Useful when iterating locally without editing config.</p>
</dd><dt id="karva-test--no-cov-on-fail"><a href="#karva-test--no-cov-on-fail"><code>--no-cov-on-fail</code></a></dt><dd><p>Do not render coverage reports when tests fail.</p>
<p>Native coverage data is still persisted.</p>
</dd><dt id="karva-test--no-fail-fast"><a href="#karva-test--no-fail-fast"><code>--no-fail-fast</code></a></dt><dd><p>Run every test regardless of how many fail.</p>
<p>Clears any <code>fail-fast</code> or <code>max-fail</code> value set in configuration. When <code>--max-fail</code> is provided alongside <code>--no-fail-fast</code>, <code>--max-fail</code> takes precedence.</p>
</dd><dt id="karva-test--no-ignore"><a href="#karva-test--no-ignore"><code>--no-ignore</code></a> <i>no-ignore</i></dt><dd><p>When set, .gitignore files will not be respected</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--no-parallel"><a href="#karva-test--no-parallel"><code>--no-parallel</code></a> <i>no-parallel</i></dt><dd><p>Disable parallel execution (equivalent to <code>--num-workers 1</code>)</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--no-tests"><a href="#karva-test--no-tests"><code>--no-tests</code></a> <i>action</i></dt><dd><p>Behavior when no tests are found to run &#91;default: auto&#93;</p>
<p>May also be set with the <code>KARVA_NO_TESTS</code> environment variable.</p><p>Possible values:</p>
<ul>
<li><code>auto</code>:  Automatically determine behavior: fail if no filter expressions were given, pass silently if filters were given</li>
<li><code>pass</code>:  Silently exit with code 0</li>
<li><code>warn</code>:  Produce a warning and exit with code 0</li>
<li><code>fail</code>:  Produce an error message and exit with a non-zero code</li>
</ul></dd><dt id="karva-test--num-workers"><a href="#karva-test--num-workers"><code>--num-workers</code></a>, <code>-n</code> <i>num-workers</i></dt><dd><p>Number of parallel workers (default: up to one per CPU core, fewer for quick suites)</p>
</dd><dt id="karva-test--output-format"><a href="#karva-test--output-format"><code>--output-format</code></a> <i>output-format</i></dt><dd><p>The format to use for printing diagnostic messages</p>
<p>Possible values:</p>
<ul>
<li><code>full</code>:  Print diagnostics verbosely, with context and helpful hints (default)</li>
<li><code>concise</code>:  Print diagnostics concisely, one per line</li>
</ul></dd><dt id="karva-test--partition"><a href="#karva-test--partition"><code>--partition</code></a> <i>strategy:m/n</i></dt><dd><p>Run only one partition of the collected tests.</p>
<p>Accepts <code>slice:M/N</code> where this run executes slice <code>M</code> of <code>N</code> total slices (1-indexed). Tests are sorted by qualified name and then distributed by cycling through slices: test 1 to slice 1, test 2 to slice 2, ..., test N+1 to slice 1, and so on. Running every <code>slice:1/N</code> through <code>slice:N/N</code> together covers every collected test exactly once.</p>
<p>Also accepts <code>hash:M/N</code>, which assigns each test to a stable bucket based on its qualified name. Hash partitioning is less balanced than <code>slice</code>, but adding or removing a test only changes that test's bucket.</p>
</dd><dt id="karva-test--profile"><a href="#karva-test--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to use.</p>
<p>Profiles are defined as <code>&#91;profile.&lt;name&gt;&#93;</code> sections in <code>karva.toml</code> (or <code>&#91;tool.karva.profile.&lt;name&gt;&#93;</code> in <code>pyproject.toml</code>) and may override <code>env</code>, <code>src</code>, <code>terminal</code>, <code>test</code>, <code>coverage</code>, <code>junit</code>, and <code>overrides</code>. The selected profile is layered on top of any <code>&#91;profile.default&#93;</code> overrides, which themselves layer on top of Karva's built-in defaults.</p>
<p>Defaults to <code>default</code>.</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd><dt id="karva-test--pytest-discovery"><a href="#karva-test--pytest-discovery"><code>--pytest-discovery</code></a> <i>pytest-discovery</i></dt><dd><p>Use pytest's test_*.py and *_test.py defaults unless filename patterns are configured</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--random-seed"><a href="#karva-test--random-seed"><code>--random-seed</code></a> <i>seed</i></dt><dd><p>Seed used by <code>--shuffle</code>. Does not enable shuffling by itself.</p>
<p>Pass <code>last</code> to reuse the most recently generated seed.</p>
</dd><dt id="karva-test--result-format"><a href="#karva-test--result-format"><code>--result-format</code></a> <i>format</i></dt><dd><p>Machine-readable test result format</p>
<p>Possible values:</p>
<ul>
<li><code>json</code>:  Write one JSON document with the full run result</li>
<li><code>jsonl</code>:  Write newline-delimited JSON records</li>
</ul></dd><dt id="karva-test--result-output"><a href="#karva-test--result-output"><code>--result-output</code></a> <i>path</i></dt><dd><p>Write machine-readable test results to this path</p>
</dd><dt id="karva-test--retry"><a href="#karva-test--retry"><code>--retry</code></a> <i>retry</i></dt><dd><p>When set, the test will retry failed tests up to this number of times</p>
</dd><dt id="karva-test--run-ignored"><a href="#karva-test--run-ignored"><code>--run-ignored</code></a> <i>run-ignored</i></dt><dd><p>Run ignored tests</p>
<p>Possible values:</p>
<ul>
<li><code>only</code>:  Run only ignored tests</li>
<li><code>all</code>:  Run both ignored and non-ignored tests</li>
</ul></dd><dt id="karva-test--run-timeout"><a href="#karva-test--run-timeout"><code>--run-timeout</code></a> <i>seconds</i></dt><dd><p>Wall-clock limit for the whole run, in seconds.</p>
<p>When the run takes longer than this duration, karva stops the remaining workers and exits with a failure status. Accepts fractional seconds such as <code>--run-timeout=1800</code> or <code>--run-timeout=0.5</code>.</p>
</dd><dt id="karva-test--show-output"><a href="#karva-test--show-output"><code>--show-output</code></a>, <code>-s</code> <i>show-output</i></dt><dd><p>Show Python stdout during test execution</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--shuffle"><a href="#karva-test--shuffle"><code>--shuffle</code></a> <i>shuffle</i></dt><dd><p>Use seeded randomized ordering instead of duration-aware scheduling</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--slow-timeout"><a href="#karva-test--slow-timeout"><code>--slow-timeout</code></a> <i>seconds</i></dt><dd><p>Threshold in seconds after which a test is flagged as slow.</p>
<p>When a test takes longer than this duration, it is reported with a <code>SLOW</code> status line (gated on <code>--status-level=slow</code> or higher) and counted in the run summary. Pass a positive number such as <code>--slow-timeout=60</code> or <code>--slow-timeout=0.5</code>.</p>
</dd><dt id="karva-test--snapshot-update"><a href="#karva-test--snapshot-update"><code>--snapshot-update</code></a> <i>snapshot-update</i></dt><dd><p>Update snapshots directly instead of creating pending <code>.snap.new</code> files.</p>
<p>When set, <code>karva.assert_snapshot()</code> will write directly to <code>.snap</code> files, accepting any changes automatically.</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--status-level"><a href="#karva-test--status-level"><code>--status-level</code></a> <i>level</i></dt><dd><p>Test result statuses to display during the run &#91;default: pass&#93;</p>
<p>May also be set with the <code>KARVA_STATUS_LEVEL</code> environment variable.</p><p>Possible values:</p>
<ul>
<li><code>none</code>:  Don't display any test result lines (or the &quot;Starting&quot; header)</li>
<li><code>fail</code>:  Only display failed test results</li>
<li><code>retry</code>:  Display failed test results plus a <code>TRY N FAIL</code> line for each failed attempt that was retried</li>
<li><code>slow</code>:  Display failed, retried, and slow test results. Karva does not yet have a slow-test threshold, so this currently behaves like <code>retry</code></li>
<li><code>pass</code>:  Display failed, retried, slow, and passing test results (default)</li>
<li><code>skip</code>:  Additionally display skipped test results</li>
<li><code>all</code>:  Display all test result statuses</li>
</ul></dd><dt id="karva-test--termination-grace-period"><a href="#karva-test--termination-grace-period"><code>--termination-grace-period</code></a> <i>seconds</i></dt><dd><p>Grace period before force-killing workers during shutdown, in seconds.</p>
<p>When karva stops workers because of Ctrl+C, fail-fast, or <code>--run-timeout</code>, it first asks them to terminate gracefully. If they are still running after this period, karva force-kills them. Pass <code>0</code> to force-kill immediately after graceful termination.</p>
</dd><dt id="karva-test--test-prefix"><a href="#karva-test--test-prefix"><code>--test-prefix</code></a> <i>test-prefix</i></dt><dd><p>The prefix of the test functions</p>
</dd><dt id="karva-test--timeout"><a href="#karva-test--timeout"><code>--timeout</code></a> <i>seconds</i></dt><dd><p>Hard per-test timeout, in seconds.</p>
<p>Tests that run longer than this duration are killed and reported as failures. A test-level <code>@karva.tags.timeout</code> decorator overrides the default for that specific test.</p>
<p>Accepts fractional seconds such as <code>--timeout=120</code> or <code>--timeout=0.5</code>.</p>
</dd><dt id="karva-test--try-import-fixtures"><a href="#karva-test--try-import-fixtures"><code>--try-import-fixtures</code></a> <i>try-import-fixtures</i></dt><dd><p>When set, we will try to import functions in each test file as well as parsing the ast to find them.</p>
<p>This is often slower, so it is not recommended for most projects.</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-test--verbose"><a href="#karva-test--verbose"><code>--verbose</code></a>, <code>-v</code></dt><dd><p>Use verbose output (or <code>-vv</code> and <code>-vvv</code> for more verbose output)</p>
</dd><dt id="karva-test--warning-filter"><a href="#karva-test--warning-filter"><code>--warning-filter</code></a>, <code>-W</code> <i>warning-filters</i></dt><dd><p>Python warning filter; repeat to add ordered rules. Later rules win. CLI rules replace configured warning-filters. Test-local tags win over CLI</p>
</dd><dt id="karva-test--watch"><a href="#karva-test--watch"><code>--watch</code></a></dt><dd><p>Re-run tests when Python source files change</p>
</dd></dl>

## karva mutate

Test the strength of a Python suite with source mutations

<h3 class="cli-reference">Usage</h3>

```
karva mutate [OPTIONS] <COMMAND>
```

<h3 class="cli-reference">Commands</h3>

<dl class="cli-reference"><dt><a href="#karva-mutate-run"><code>karva mutate run</code></a></dt><dd><p>Verify the baseline and execute mutations, reusing valid results</p></dd>
<dt><a href="#karva-mutate-results"><code>karva mutate results</code></a></dt><dd><p>Report stored results without running tests</p></dd>
<dt><a href="#karva-mutate-show"><code>karva mutate show</code></a></dt><dd><p>Show a candidate's exact diff, outcome, duration, and executed tests</p></dd>
<dt><a href="#karva-mutate-retest"><code>karva mutate retest</code></a></dt><dd><p>Rerun recorded candidates after changing tests</p></dd>
<dt><a href="#karva-mutate-apply"><code>karva mutate apply</code></a></dt><dd><p>Apply one source-bound candidate, refusing stale or conflicting source</p></dd>
<dt><a href="#karva-mutate-help"><code>karva mutate help</code></a></dt><dd><p>Print this message or the help of the given subcommand(s)</p></dd>
</dl>

### karva mutate run

Verify the baseline and execute mutations, reusing valid results

<h3 class="cli-reference">Usage</h3>

```
karva mutate run [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-mutate-run--config-file"><a href="#karva-mutate-run--config-file"><code>--config-file</code></a> <i>config-file</i></dt><dd><p>Explicit configuration file, replacing automatic discovery</p>
</dd><dt id="karva-mutate-run--exclude"><a href="#karva-mutate-run--exclude"><code>--exclude</code></a> <i>exclude</i></dt><dd><p>Project-relative exclusion glob; repeat to exclude more paths</p>
</dd><dt id="karva-mutate-run--full-suite"><a href="#karva-mutate-run--full-suite"><code>--full-suite</code></a></dt><dd><p>Run every test for every candidate, bypassing affected-test ordering</p>
</dd><dt id="karva-mutate-run--help"><a href="#karva-mutate-run--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-mutate-run--json"><a href="#karva-mutate-run--json"><code>--json</code></a></dt><dd><p>Emit native, versioned JSON instead of terminal text</p>
</dd><dt id="karva-mutate-run--no-cache"><a href="#karva-mutate-run--no-cache"><code>--no-cache</code></a></dt><dd><p>Rerun candidates even when prior results remain valid</p>
</dd><dt id="karva-mutate-run--operator"><a href="#karva-mutate-run--operator"><code>--operator</code></a> <i>operator</i></dt><dd><p>Mutation family: literal, comparison, boolean, arithmetic, control-flow, return</p>
</dd><dt id="karva-mutate-run--outcome"><a href="#karva-mutate-run--outcome"><code>--outcome</code></a> <i>outcome</i></dt><dd><p>Prior outcome: pending, killed, survived, uncovered, timed-out, invalid, errored</p>
</dd><dt id="karva-mutate-run--path"><a href="#karva-mutate-run--path"><code>--path</code></a> <i>path</i></dt><dd><p>Project-relative path glob; repeat to include more paths</p>
</dd><dt id="karva-mutate-run--profile"><a href="#karva-mutate-run--profile"><code>--profile</code></a> <i>profile</i></dt><dd><p>Configuration profile to resolve</p>
</dd><dt id="karva-mutate-run--source"><a href="#karva-mutate-run--source"><code>--source</code></a> <i>source</i></dt><dd><p>Files or directories containing application source, relative to project root</p>
</dd><dt id="karva-mutate-run--symbol"><a href="#karva-mutate-run--symbol"><code>--symbol</code></a> <i>symbol</i></dt><dd><p>Qualified symbol glob; repeat to include more symbols</p>
</dd><dt id="karva-mutate-run--timeout"><a href="#karva-mutate-run--timeout"><code>--timeout</code></a> <i>timeout</i></dt><dd><p>Override the measured per-mutant budget, in seconds; must be positive and finite</p>
</dd><dt id="karva-mutate-run--workers"><a href="#karva-mutate-run--workers"><code>--workers</code></a>, <code>-n</code> <i>workers</i></dt><dd><p>Maximum simultaneously running mutant workers</p>
</dd></dl>

### karva mutate results

Report stored results without running tests

<h3 class="cli-reference">Usage</h3>

```
karva mutate results [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-mutate-results--config-file"><a href="#karva-mutate-results--config-file"><code>--config-file</code></a> <i>config-file</i></dt><dd><p>Explicit configuration file, replacing automatic discovery</p>
</dd><dt id="karva-mutate-results--help"><a href="#karva-mutate-results--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-mutate-results--json"><a href="#karva-mutate-results--json"><code>--json</code></a></dt><dd><p>Emit native, versioned JSON instead of terminal text</p>
</dd><dt id="karva-mutate-results--operator"><a href="#karva-mutate-results--operator"><code>--operator</code></a> <i>operator</i></dt><dd><p>Mutation family: literal, comparison, boolean, arithmetic, control-flow, return</p>
</dd><dt id="karva-mutate-results--outcome"><a href="#karva-mutate-results--outcome"><code>--outcome</code></a> <i>outcome</i></dt><dd><p>Prior outcome: pending, killed, survived, uncovered, timed-out, invalid, errored</p>
</dd><dt id="karva-mutate-results--path"><a href="#karva-mutate-results--path"><code>--path</code></a> <i>path</i></dt><dd><p>Project-relative path glob; repeat to include more paths</p>
</dd><dt id="karva-mutate-results--profile"><a href="#karva-mutate-results--profile"><code>--profile</code></a> <i>profile</i></dt><dd><p>Configuration profile to resolve</p>
</dd><dt id="karva-mutate-results--symbol"><a href="#karva-mutate-results--symbol"><code>--symbol</code></a> <i>symbol</i></dt><dd><p>Qualified symbol glob; repeat to include more symbols</p>
</dd></dl>

### karva mutate show

Show a candidate's exact diff, outcome, duration, and executed tests

<h3 class="cli-reference">Usage</h3>

```
karva mutate show [OPTIONS] <MUTANT>
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-mutate-show--mutant"><a href="#karva-mutate-show--mutant"><code>MUTANT</code></a></dt><dd><p>Full mutant ID or unique ID prefix</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-mutate-show--config-file"><a href="#karva-mutate-show--config-file"><code>--config-file</code></a> <i>config-file</i></dt><dd><p>Explicit configuration file, replacing automatic discovery</p>
</dd><dt id="karva-mutate-show--help"><a href="#karva-mutate-show--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-mutate-show--json"><a href="#karva-mutate-show--json"><code>--json</code></a></dt><dd><p>Emit native, versioned JSON instead of terminal text</p>
</dd><dt id="karva-mutate-show--profile"><a href="#karva-mutate-show--profile"><code>--profile</code></a> <i>profile</i></dt><dd><p>Configuration profile to resolve</p>
</dd></dl>

### karva mutate retest

Rerun recorded candidates after changing tests

<h3 class="cli-reference">Usage</h3>

```
karva mutate retest [OPTIONS] [MUTANT]
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-mutate-retest--mutant"><a href="#karva-mutate-retest--mutant"><code>MUTANT</code></a></dt><dd><p>Optional full mutant ID or unique ID prefix; omit to retest the filtered set</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-mutate-retest--config-file"><a href="#karva-mutate-retest--config-file"><code>--config-file</code></a> <i>config-file</i></dt><dd><p>Explicit configuration file, replacing automatic discovery</p>
</dd><dt id="karva-mutate-retest--exclude"><a href="#karva-mutate-retest--exclude"><code>--exclude</code></a> <i>exclude</i></dt><dd><p>Project-relative exclusion glob; repeat to exclude more paths</p>
</dd><dt id="karva-mutate-retest--full-suite"><a href="#karva-mutate-retest--full-suite"><code>--full-suite</code></a></dt><dd><p>Run every test for every candidate, bypassing affected-test ordering</p>
</dd><dt id="karva-mutate-retest--help"><a href="#karva-mutate-retest--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-mutate-retest--json"><a href="#karva-mutate-retest--json"><code>--json</code></a></dt><dd><p>Emit native, versioned JSON instead of terminal text</p>
</dd><dt id="karva-mutate-retest--no-cache"><a href="#karva-mutate-retest--no-cache"><code>--no-cache</code></a></dt><dd><p>Rerun candidates even when prior results remain valid</p>
</dd><dt id="karva-mutate-retest--operator"><a href="#karva-mutate-retest--operator"><code>--operator</code></a> <i>operator</i></dt><dd><p>Mutation family: literal, comparison, boolean, arithmetic, control-flow, return</p>
</dd><dt id="karva-mutate-retest--outcome"><a href="#karva-mutate-retest--outcome"><code>--outcome</code></a> <i>outcome</i></dt><dd><p>Prior outcome: pending, killed, survived, uncovered, timed-out, invalid, errored</p>
</dd><dt id="karva-mutate-retest--path"><a href="#karva-mutate-retest--path"><code>--path</code></a> <i>path</i></dt><dd><p>Project-relative path glob; repeat to include more paths</p>
</dd><dt id="karva-mutate-retest--profile"><a href="#karva-mutate-retest--profile"><code>--profile</code></a> <i>profile</i></dt><dd><p>Configuration profile to resolve</p>
</dd><dt id="karva-mutate-retest--source"><a href="#karva-mutate-retest--source"><code>--source</code></a> <i>source</i></dt><dd><p>Files or directories containing application source, relative to project root</p>
</dd><dt id="karva-mutate-retest--symbol"><a href="#karva-mutate-retest--symbol"><code>--symbol</code></a> <i>symbol</i></dt><dd><p>Qualified symbol glob; repeat to include more symbols</p>
</dd><dt id="karva-mutate-retest--timeout"><a href="#karva-mutate-retest--timeout"><code>--timeout</code></a> <i>timeout</i></dt><dd><p>Override the measured per-mutant budget, in seconds; must be positive and finite</p>
</dd><dt id="karva-mutate-retest--workers"><a href="#karva-mutate-retest--workers"><code>--workers</code></a>, <code>-n</code> <i>workers</i></dt><dd><p>Maximum simultaneously running mutant workers</p>
</dd></dl>

### karva mutate apply

Apply one source-bound candidate, refusing stale or conflicting source

<h3 class="cli-reference">Usage</h3>

```
karva mutate apply [OPTIONS] <MUTANT>
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-mutate-apply--mutant"><a href="#karva-mutate-apply--mutant"><code>MUTANT</code></a></dt><dd><p>Full mutant ID or unique ID prefix</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-mutate-apply--config-file"><a href="#karva-mutate-apply--config-file"><code>--config-file</code></a> <i>config-file</i></dt><dd><p>Explicit configuration file, replacing automatic discovery</p>
</dd><dt id="karva-mutate-apply--help"><a href="#karva-mutate-apply--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-mutate-apply--json"><a href="#karva-mutate-apply--json"><code>--json</code></a></dt><dd><p>Emit native, versioned JSON instead of terminal text</p>
</dd><dt id="karva-mutate-apply--profile"><a href="#karva-mutate-apply--profile"><code>--profile</code></a> <i>profile</i></dt><dd><p>Configuration profile to resolve</p>
</dd></dl>

### karva mutate help

Print this message or the help of the given subcommand(s)

<h3 class="cli-reference">Usage</h3>

```
karva mutate help [COMMAND]
```

## karva migrate

Preview or apply safe migrations from pytest APIs to Karva APIs

<h3 class="cli-reference">Usage</h3>

```
karva migrate [OPTIONS] <PATH>...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-migrate--paths"><a href="#karva-migrate--paths"><code>PATHS</code></a></dt><dd><p>Python files to inspect. Directories are intentionally rejected in this first version</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-migrate--diff"><a href="#karva-migrate--diff"><code>--diff</code></a></dt><dd><p>Show a unified diff without changing files. This is the default mode</p>
</dd><dt id="karva-migrate--fix"><a href="#karva-migrate--fix"><code>--fix</code></a></dt><dd><p>Apply only transformations that are fully understood and safe</p>
</dd><dt id="karva-migrate--help"><a href="#karva-migrate--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

## karva snapshot

Manage snapshots created by `karva.assert_snapshot()`

<h3 class="cli-reference">Usage</h3>

```
karva snapshot <COMMAND>
```

<h3 class="cli-reference">Commands</h3>

<dl class="cli-reference"><dt><a href="#karva-snapshot-accept"><code>karva snapshot accept</code></a></dt><dd><p>Accept all (or filtered) pending snapshots</p></dd>
<dt><a href="#karva-snapshot-reject"><code>karva snapshot reject</code></a></dt><dd><p>Reject all (or filtered) pending snapshots</p></dd>
<dt><a href="#karva-snapshot-pending"><code>karva snapshot pending</code></a></dt><dd><p>List pending snapshots</p></dd>
<dt><a href="#karva-snapshot-review"><code>karva snapshot review</code></a></dt><dd><p>Interactively review pending snapshots</p></dd>
<dt><a href="#karva-snapshot-prune"><code>karva snapshot prune</code></a></dt><dd><p>Remove snapshot files whose source test no longer exists</p></dd>
<dt><a href="#karva-snapshot-delete"><code>karva snapshot delete</code></a></dt><dd><p>Delete all (or filtered) snapshot files (.snap and .snap.new)</p></dd>
<dt><a href="#karva-snapshot-help"><code>karva snapshot help</code></a></dt><dd><p>Print this message or the help of the given subcommand(s)</p></dd>
</dl>

### karva snapshot accept

Accept all (or filtered) pending snapshots

<h3 class="cli-reference">Usage</h3>

```
karva snapshot accept [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-snapshot-accept--paths"><a href="#karva-snapshot-accept--paths"><code>PATHS</code></a></dt><dd><p>Optional paths to filter snapshots by directory or file</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-snapshot-accept--help"><a href="#karva-snapshot-accept--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva snapshot reject

Reject all (or filtered) pending snapshots

<h3 class="cli-reference">Usage</h3>

```
karva snapshot reject [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-snapshot-reject--paths"><a href="#karva-snapshot-reject--paths"><code>PATHS</code></a></dt><dd><p>Optional paths to filter snapshots by directory or file</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-snapshot-reject--help"><a href="#karva-snapshot-reject--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva snapshot pending

List pending snapshots

<h3 class="cli-reference">Usage</h3>

```
karva snapshot pending [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-snapshot-pending--paths"><a href="#karva-snapshot-pending--paths"><code>PATHS</code></a></dt><dd><p>Optional paths to filter snapshots by directory or file</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-snapshot-pending--help"><a href="#karva-snapshot-pending--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva snapshot review

Interactively review pending snapshots

<h3 class="cli-reference">Usage</h3>

```
karva snapshot review [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-snapshot-review--paths"><a href="#karva-snapshot-review--paths"><code>PATHS</code></a></dt><dd><p>Optional paths to filter snapshots by directory or file</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-snapshot-review--help"><a href="#karva-snapshot-review--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva snapshot prune

Remove snapshot files whose source test no longer exists

<h3 class="cli-reference">Usage</h3>

```
karva snapshot prune [OPTIONS] [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-snapshot-prune--paths"><a href="#karva-snapshot-prune--paths"><code>PATHS</code></a></dt><dd><p>Optional paths to filter snapshots by directory or file</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-snapshot-prune--dry-run"><a href="#karva-snapshot-prune--dry-run"><code>--dry-run</code></a></dt><dd><p>Show which snapshots would be removed without deleting them</p>
</dd><dt id="karva-snapshot-prune--help"><a href="#karva-snapshot-prune--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva snapshot delete

Delete all (or filtered) snapshot files (.snap and .snap.new)

<h3 class="cli-reference">Usage</h3>

```
karva snapshot delete [OPTIONS] [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-snapshot-delete--paths"><a href="#karva-snapshot-delete--paths"><code>PATHS</code></a></dt><dd><p>Optional paths to filter which snapshot files are deleted</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-snapshot-delete--dry-run"><a href="#karva-snapshot-delete--dry-run"><code>--dry-run</code></a></dt><dd><p>Show which snapshot files would be deleted without removing them</p>
</dd><dt id="karva-snapshot-delete--help"><a href="#karva-snapshot-delete--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva snapshot help

Print this message or the help of the given subcommand(s)

<h3 class="cli-reference">Usage</h3>

```
karva snapshot help [COMMAND]
```

## karva coverage

Read and report native Karva coverage data

<h3 class="cli-reference">Usage</h3>

```
karva coverage [OPTIONS] <COMMAND>
```

<h3 class="cli-reference">Commands</h3>

<dl class="cli-reference"><dt><a href="#karva-coverage-report"><code>karva coverage report</code></a></dt><dd><p>Print the compact terminal coverage report</p></dd>
<dt><a href="#karva-coverage-html"><code>karva coverage html</code></a></dt><dd><p>Generate a navigable annotated HTML coverage report</p></dd>
<dt><a href="#karva-coverage-xml"><code>karva coverage xml</code></a></dt><dd><p>Generate a Cobertura-compatible XML coverage report</p></dd>
<dt><a href="#karva-coverage-json"><code>karva coverage json</code></a></dt><dd><p>Export documented JSON coverage data</p></dd>
<dt><a href="#karva-coverage-lcov"><code>karva coverage lcov</code></a></dt><dd><p>Generate an LCOV tracefile</p></dd>
<dt><a href="#karva-coverage-combine"><code>karva coverage combine</code></a></dt><dd><p>Combine native coverage artifacts</p></dd>
<dt><a href="#karva-coverage-erase"><code>karva coverage erase</code></a></dt><dd><p>Delete native combined and shard coverage data</p></dd>
<dt><a href="#karva-coverage-help"><code>karva coverage help</code></a></dt><dd><p>Print this message or the help of the given subcommand(s)</p></dd>
</dl>

### karva coverage report

Print the compact terminal coverage report

<h3 class="cli-reference">Usage</h3>

```
karva coverage report [OPTIONS] [SELECTOR]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-coverage-report--selectors"><a href="#karva-coverage-report--selectors"><code>SELECTORS</code></a></dt><dd><p>File paths, directories, or dotted module names to include</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-coverage-report--append"><a href="#karva-coverage-report--append"><code>--append</code></a> <i>append</i></dt><dd><p>Append to the output file instead of replacing it</p>
<p>Possible values:</p>
<ul>
<li><code>true</code></li>
<li><code>false</code></li>
</ul></dd><dt id="karva-coverage-report--config-file"><a href="#karva-coverage-report--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-coverage-report--contexts"><a href="#karva-coverage-report--contexts"><code>--contexts</code></a> <i>regex</i></dt><dd><p>Include execution attributed to a matching context regular expression</p>
</dd><dt id="karva-coverage-report--data-file"><a href="#karva-coverage-report--data-file"><code>--data-file</code></a> <i>path</i></dt><dd><p>Native coverage artifact path, relative to the project root</p>
</dd><dt id="karva-coverage-report--fail-under"><a href="#karva-coverage-report--fail-under"><code>--fail-under</code></a> <i>percent</i></dt><dd><p>Fail when total coverage is below this percentage</p>
</dd><dt id="karva-coverage-report--format"><a href="#karva-coverage-report--format"><code>--format</code></a> <i>format</i></dt><dd><p>Report representation</p>
<p>&#91;default: text&#93;</p><p>Possible values:</p>
<ul>
<li><code>text</code>:  Human-readable aligned table</li>
<li><code>markdown</code>:  GitHub-flavored Markdown table</li>
<li><code>total</code>:  Numeric total percentage only</li>
</ul></dd><dt id="karva-coverage-report--help"><a href="#karva-coverage-report--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help (see a summary with '-h')</p>
</dd><dt id="karva-coverage-report--include"><a href="#karva-coverage-report--include"><code>--include</code></a> <i>glob</i></dt><dd><p>Include only report paths matching this glob</p>
</dd><dt id="karva-coverage-report--omit"><a href="#karva-coverage-report--omit"><code>--omit</code></a> <i>glob</i></dt><dd><p>Exclude report paths matching this glob after inclusion</p>
</dd><dt id="karva-coverage-report--output"><a href="#karva-coverage-report--output"><code>--output</code></a> <i>path</i></dt><dd><p>Write the report to this path instead of stdout</p>
</dd><dt id="karva-coverage-report--precision"><a href="#karva-coverage-report--precision"><code>--precision</code></a> <i>n</i></dt><dd><p>Decimal places shown in coverage percentages</p>
</dd><dt id="karva-coverage-report--profile"><a href="#karva-coverage-report--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd><dt id="karva-coverage-report--show-missing"><a href="#karva-coverage-report--show-missing"><code>--show-missing</code></a></dt><dd><p>Show missing line ranges and branch arcs</p>
</dd><dt id="karva-coverage-report--skip-covered"><a href="#karva-coverage-report--skip-covered"><code>--skip-covered</code></a></dt><dd><p>Hide files with complete coverage without changing totals</p>
</dd><dt id="karva-coverage-report--skip-empty"><a href="#karva-coverage-report--skip-empty"><code>--skip-empty</code></a></dt><dd><p>Hide files with no statements or branches without changing totals</p>
</dd><dt id="karva-coverage-report--sort"><a href="#karva-coverage-report--sort"><code>--sort</code></a> <i>sort</i></dt><dd><p>Column used to order displayed files</p>
<p>&#91;default: name&#93;</p><p>Possible values:</p>
<ul>
<li><code>name</code>:  Source path</li>
<li><code>statements</code>:  Statement count</li>
<li><code>misses</code>:  Missing statement count</li>
<li><code>branches</code>:  Branch count</li>
<li><code>partial-branches</code>:  Partial branch count</li>
<li><code>coverage</code>:  Coverage percentage</li>
</ul></dd></dl>

### karva coverage html

Generate a navigable annotated HTML coverage report

<h3 class="cli-reference">Usage</h3>

```
karva coverage html [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-coverage-html--config-file"><a href="#karva-coverage-html--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-coverage-html--contexts"><a href="#karva-coverage-html--contexts"><code>--contexts</code></a> <i>regex</i></dt><dd><p>Include execution attributed to a matching context regular expression</p>
</dd><dt id="karva-coverage-html--data-file"><a href="#karva-coverage-html--data-file"><code>--data-file</code></a> <i>path</i></dt><dd><p>Native coverage artifact path, relative to the project root</p>
</dd><dt id="karva-coverage-html--directory"><a href="#karva-coverage-html--directory"><code>--directory</code></a> <i>path</i></dt><dd><p>Directory receiving the report files</p>
<p>&#91;default: htmlcov&#93;</p></dd><dt id="karva-coverage-html--fail-under"><a href="#karva-coverage-html--fail-under"><code>--fail-under</code></a> <i>percent</i></dt><dd><p>Fail when total coverage is below this percentage</p>
</dd><dt id="karva-coverage-html--help"><a href="#karva-coverage-html--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-coverage-html--include"><a href="#karva-coverage-html--include"><code>--include</code></a> <i>glob</i></dt><dd><p>Include only report paths matching this glob</p>
</dd><dt id="karva-coverage-html--omit"><a href="#karva-coverage-html--omit"><code>--omit</code></a> <i>glob</i></dt><dd><p>Exclude report paths matching this glob after inclusion</p>
</dd><dt id="karva-coverage-html--precision"><a href="#karva-coverage-html--precision"><code>--precision</code></a> <i>n</i></dt><dd><p>Decimal places shown in coverage percentages</p>
</dd><dt id="karva-coverage-html--profile"><a href="#karva-coverage-html--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd><dt id="karva-coverage-html--show-contexts"><a href="#karva-coverage-html--show-contexts"><code>--show-contexts</code></a></dt><dd><p>Show execution contexts beside annotated source lines</p>
</dd><dt id="karva-coverage-html--skip-covered"><a href="#karva-coverage-html--skip-covered"><code>--skip-covered</code></a></dt><dd><p>Omit fully covered source pages from the index</p>
</dd><dt id="karva-coverage-html--skip-empty"><a href="#karva-coverage-html--skip-empty"><code>--skip-empty</code></a></dt><dd><p>Omit sources with no statements or branches from the index</p>
</dd><dt id="karva-coverage-html--title"><a href="#karva-coverage-html--title"><code>--title</code></a> <i>title</i></dt><dd><p>Report title shown in the browser</p>
<p>&#91;default: Coverage report&#93;</p></dd></dl>

### karva coverage xml

Generate a Cobertura-compatible XML coverage report

<h3 class="cli-reference">Usage</h3>

```
karva coverage xml [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-coverage-xml--config-file"><a href="#karva-coverage-xml--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-coverage-xml--contexts"><a href="#karva-coverage-xml--contexts"><code>--contexts</code></a> <i>regex</i></dt><dd><p>Include execution attributed to a matching context regular expression</p>
</dd><dt id="karva-coverage-xml--data-file"><a href="#karva-coverage-xml--data-file"><code>--data-file</code></a> <i>path</i></dt><dd><p>Native coverage artifact path, relative to the project root</p>
</dd><dt id="karva-coverage-xml--fail-under"><a href="#karva-coverage-xml--fail-under"><code>--fail-under</code></a> <i>percent</i></dt><dd><p>Fail when total coverage is below this percentage</p>
</dd><dt id="karva-coverage-xml--help"><a href="#karva-coverage-xml--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-coverage-xml--include"><a href="#karva-coverage-xml--include"><code>--include</code></a> <i>glob</i></dt><dd><p>Include only report paths matching this glob</p>
</dd><dt id="karva-coverage-xml--omit"><a href="#karva-coverage-xml--omit"><code>--omit</code></a> <i>glob</i></dt><dd><p>Exclude report paths matching this glob after inclusion</p>
</dd><dt id="karva-coverage-xml--output"><a href="#karva-coverage-xml--output"><code>--output</code></a> <i>path</i></dt><dd><p>Path receiving the XML report</p>
<p>&#91;default: coverage.xml&#93;</p></dd><dt id="karva-coverage-xml--precision"><a href="#karva-coverage-xml--precision"><code>--precision</code></a> <i>n</i></dt><dd><p>Decimal places shown in coverage percentages</p>
</dd><dt id="karva-coverage-xml--profile"><a href="#karva-coverage-xml--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd></dl>

### karva coverage json

Export documented JSON coverage data

<h3 class="cli-reference">Usage</h3>

```
karva coverage json [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-coverage-json--config-file"><a href="#karva-coverage-json--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-coverage-json--contexts"><a href="#karva-coverage-json--contexts"><code>--contexts</code></a> <i>regex</i></dt><dd><p>Include execution attributed to a matching context regular expression</p>
</dd><dt id="karva-coverage-json--data-file"><a href="#karva-coverage-json--data-file"><code>--data-file</code></a> <i>path</i></dt><dd><p>Native coverage artifact path, relative to the project root</p>
</dd><dt id="karva-coverage-json--fail-under"><a href="#karva-coverage-json--fail-under"><code>--fail-under</code></a> <i>percent</i></dt><dd><p>Fail when total coverage is below this percentage</p>
</dd><dt id="karva-coverage-json--help"><a href="#karva-coverage-json--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-coverage-json--include"><a href="#karva-coverage-json--include"><code>--include</code></a> <i>glob</i></dt><dd><p>Include only report paths matching this glob</p>
</dd><dt id="karva-coverage-json--omit"><a href="#karva-coverage-json--omit"><code>--omit</code></a> <i>glob</i></dt><dd><p>Exclude report paths matching this glob after inclusion</p>
</dd><dt id="karva-coverage-json--output"><a href="#karva-coverage-json--output"><code>--output</code></a> <i>path</i></dt><dd><p>Path receiving the JSON report</p>
<p>&#91;default: coverage.json&#93;</p></dd><dt id="karva-coverage-json--precision"><a href="#karva-coverage-json--precision"><code>--precision</code></a> <i>n</i></dt><dd><p>Decimal places shown in coverage percentages</p>
</dd><dt id="karva-coverage-json--pretty-print"><a href="#karva-coverage-json--pretty-print"><code>--pretty-print</code></a></dt><dd><p>Format output with indentation and line breaks</p>
</dd><dt id="karva-coverage-json--profile"><a href="#karva-coverage-json--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd><dt id="karva-coverage-json--show-contexts"><a href="#karva-coverage-json--show-contexts"><code>--show-contexts</code></a></dt><dd><p>Include per-line execution contexts</p>
</dd></dl>

### karva coverage lcov

Generate an LCOV tracefile

<h3 class="cli-reference">Usage</h3>

```
karva coverage lcov [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-coverage-lcov--config-file"><a href="#karva-coverage-lcov--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-coverage-lcov--contexts"><a href="#karva-coverage-lcov--contexts"><code>--contexts</code></a> <i>regex</i></dt><dd><p>Include execution attributed to a matching context regular expression</p>
</dd><dt id="karva-coverage-lcov--data-file"><a href="#karva-coverage-lcov--data-file"><code>--data-file</code></a> <i>path</i></dt><dd><p>Native coverage artifact path, relative to the project root</p>
</dd><dt id="karva-coverage-lcov--fail-under"><a href="#karva-coverage-lcov--fail-under"><code>--fail-under</code></a> <i>percent</i></dt><dd><p>Fail when total coverage is below this percentage</p>
</dd><dt id="karva-coverage-lcov--help"><a href="#karva-coverage-lcov--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-coverage-lcov--include"><a href="#karva-coverage-lcov--include"><code>--include</code></a> <i>glob</i></dt><dd><p>Include only report paths matching this glob</p>
</dd><dt id="karva-coverage-lcov--omit"><a href="#karva-coverage-lcov--omit"><code>--omit</code></a> <i>glob</i></dt><dd><p>Exclude report paths matching this glob after inclusion</p>
</dd><dt id="karva-coverage-lcov--output"><a href="#karva-coverage-lcov--output"><code>--output</code></a> <i>path</i></dt><dd><p>Path receiving the LCOV tracefile</p>
<p>&#91;default: coverage.lcov&#93;</p></dd><dt id="karva-coverage-lcov--precision"><a href="#karva-coverage-lcov--precision"><code>--precision</code></a> <i>n</i></dt><dd><p>Decimal places shown in coverage percentages</p>
</dd><dt id="karva-coverage-lcov--profile"><a href="#karva-coverage-lcov--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd></dl>

### karva coverage combine

Combine native coverage artifacts

<h3 class="cli-reference">Usage</h3>

```
karva coverage combine [OPTIONS] [PATH]...
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-coverage-combine--inputs"><a href="#karva-coverage-combine--inputs"><code>INPUTS</code></a></dt><dd><p>Native coverage files or directories containing them</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-coverage-combine--append"><a href="#karva-coverage-combine--append"><code>--append</code></a></dt><dd><p>Include an existing combined artifact in the result</p>
</dd><dt id="karva-coverage-combine--config-file"><a href="#karva-coverage-combine--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-coverage-combine--contexts"><a href="#karva-coverage-combine--contexts"><code>--contexts</code></a> <i>regex</i></dt><dd><p>Include execution attributed to a matching context regular expression</p>
</dd><dt id="karva-coverage-combine--data-file"><a href="#karva-coverage-combine--data-file"><code>--data-file</code></a> <i>path</i></dt><dd><p>Native coverage artifact path, relative to the project root</p>
</dd><dt id="karva-coverage-combine--fail-under"><a href="#karva-coverage-combine--fail-under"><code>--fail-under</code></a> <i>percent</i></dt><dd><p>Fail when total coverage is below this percentage</p>
</dd><dt id="karva-coverage-combine--help"><a href="#karva-coverage-combine--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-coverage-combine--include"><a href="#karva-coverage-combine--include"><code>--include</code></a> <i>glob</i></dt><dd><p>Include only report paths matching this glob</p>
</dd><dt id="karva-coverage-combine--keep"><a href="#karva-coverage-combine--keep"><code>--keep</code></a></dt><dd><p>Keep input artifacts after a successful combination</p>
</dd><dt id="karva-coverage-combine--omit"><a href="#karva-coverage-combine--omit"><code>--omit</code></a> <i>glob</i></dt><dd><p>Exclude report paths matching this glob after inclusion</p>
</dd><dt id="karva-coverage-combine--precision"><a href="#karva-coverage-combine--precision"><code>--precision</code></a> <i>n</i></dt><dd><p>Decimal places shown in coverage percentages</p>
</dd><dt id="karva-coverage-combine--profile"><a href="#karva-coverage-combine--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd></dl>

### karva coverage erase

Delete native combined and shard coverage data

<h3 class="cli-reference">Usage</h3>

```
karva coverage erase [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-coverage-erase--config-file"><a href="#karva-coverage-erase--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-coverage-erase--contexts"><a href="#karva-coverage-erase--contexts"><code>--contexts</code></a> <i>regex</i></dt><dd><p>Include execution attributed to a matching context regular expression</p>
</dd><dt id="karva-coverage-erase--data-file"><a href="#karva-coverage-erase--data-file"><code>--data-file</code></a> <i>path</i></dt><dd><p>Native coverage artifact path, relative to the project root</p>
</dd><dt id="karva-coverage-erase--fail-under"><a href="#karva-coverage-erase--fail-under"><code>--fail-under</code></a> <i>percent</i></dt><dd><p>Fail when total coverage is below this percentage</p>
</dd><dt id="karva-coverage-erase--help"><a href="#karva-coverage-erase--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd><dt id="karva-coverage-erase--include"><a href="#karva-coverage-erase--include"><code>--include</code></a> <i>glob</i></dt><dd><p>Include only report paths matching this glob</p>
</dd><dt id="karva-coverage-erase--omit"><a href="#karva-coverage-erase--omit"><code>--omit</code></a> <i>glob</i></dt><dd><p>Exclude report paths matching this glob after inclusion</p>
</dd><dt id="karva-coverage-erase--precision"><a href="#karva-coverage-erase--precision"><code>--precision</code></a> <i>n</i></dt><dd><p>Decimal places shown in coverage percentages</p>
</dd><dt id="karva-coverage-erase--profile"><a href="#karva-coverage-erase--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd></dl>

### karva coverage help

Print this message or the help of the given subcommand(s)

<h3 class="cli-reference">Usage</h3>

```
karva coverage help [COMMAND]
```

## karva cache

Manage the karva cache

<h3 class="cli-reference">Usage</h3>

```
karva cache <COMMAND>
```

<h3 class="cli-reference">Commands</h3>

<dl class="cli-reference"><dt><a href="#karva-cache-prune"><code>karva cache prune</code></a></dt><dd><p>Remove all but the most recent test run from the cache</p></dd>
<dt><a href="#karva-cache-clean"><code>karva cache clean</code></a></dt><dd><p>Remove the entire cache directory</p></dd>
<dt><a href="#karva-cache-help"><code>karva cache help</code></a></dt><dd><p>Print this message or the help of the given subcommand(s)</p></dd>
</dl>

### karva cache prune

Remove all but the most recent test run from the cache

<h3 class="cli-reference">Usage</h3>

```
karva cache prune
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-cache-prune--help"><a href="#karva-cache-prune--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva cache clean

Remove the entire cache directory

<h3 class="cli-reference">Usage</h3>

```
karva cache clean
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-cache-clean--help"><a href="#karva-cache-clean--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

### karva cache help

Print this message or the help of the given subcommand(s)

<h3 class="cli-reference">Usage</h3>

```
karva cache help [COMMAND]
```

## karva show-config

Print the resolved configuration karva would run with

<h3 class="cli-reference">Usage</h3>

```
karva show-config [OPTIONS]
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-show-config--config-file"><a href="#karva-show-config--config-file"><code>--config-file</code></a> <i>path</i></dt><dd><p>The path to a <code>karva.toml</code> file to use for configuration</p>
<p>May also be set with the <code>KARVA_CONFIG_FILE</code> environment variable.</p></dd><dt id="karva-show-config--help"><a href="#karva-show-config--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help (see a summary with '-h')</p>
</dd><dt id="karva-show-config--profile"><a href="#karva-show-config--profile"><code>--profile</code></a>, <code>-P</code> <i>name</i></dt><dd><p>Configuration profile to resolve.</p>
<p>Defaults to <code>default</code>.</p>
<p>May also be set with the <code>KARVA_PROFILE</code> environment variable.</p></dd></dl>

## karva server

Run the language server

<h3 class="cli-reference">Usage</h3>

```
karva server
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-server--help"><a href="#karva-server--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

## karva generate-shell-completion

Generate shell completion

<h3 class="cli-reference">Usage</h3>

```
karva generate-shell-completion <SHELL>
```

<h3 class="cli-reference">Arguments</h3>

<dl class="cli-reference"><dt id="karva-generate-shell-completion--shell"><a href="#karva-generate-shell-completion--shell"><code>SHELL</code></a></dt><dd><p>The shell to generate the completion script for</p>
</dd></dl>

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-generate-shell-completion--help"><a href="#karva-generate-shell-completion--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

## karva version

Display Karva's version

<h3 class="cli-reference">Usage</h3>

```
karva version
```

<h3 class="cli-reference">Options</h3>

<dl class="cli-reference"><dt id="karva-version--help"><a href="#karva-version--help"><code>--help</code></a>, <code>-h</code></dt><dd><p>Print help</p>
</dd></dl>

## karva help

Print this message or the help of the given subcommand(s)

<h3 class="cli-reference">Usage</h3>

```
karva help [COMMAND]
```

