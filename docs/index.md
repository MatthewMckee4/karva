---
title: Karva
description: A Python test framework, written in Rust.
---

<div class="home-hero">
  <div class="home-intro">
    <h1>Karva</h1>
    <p>A Python test framework written in Rust. Run tests in parallel across isolated Python workers.</p>
    <div class="hero-actions">
      <a class="md-button md-button--primary" href="get-started/tutorial/">Run your first test</a>
      <a href="usage/">Browse guides →</a>
    </div>
    <small>Karva is in alpha. <a href="usage/running-tests/pytest-compatibility/">Check pytest compatibility</a></small>
  </div>
  <section class="performance">
    <h2>Suite runtime</h2>
    <div class="benchmark-chart" role="group" aria-label="Benchmark runtime comparison">
      <div class="benchmark-row benchmark-row--karva">
        <strong>Karva</strong><progress max="6" value="0.53" aria-label="Karva: 0.53 seconds">0.53 seconds</progress><span>0.53s</span>
      </div>
      <div class="benchmark-row benchmark-row--xdist">
        <strong>pytest-xdist</strong><progress max="6" value="4.76" aria-label="pytest-xdist: 4.76 seconds">4.76 seconds</progress><span>4.76s</span>
      </div>
      <div class="benchmark-row benchmark-row--pytest">
        <strong>pytest</strong><progress max="6" value="5.25" aria-label="pytest: 5.25 seconds">5.25 seconds</progress><span>5.25s</span>
      </div>
      <small>Mean of 100 runs of <a href="https://pypi.org/project/tinycss2/1.5.1/">tinycss2 1.5.1</a> (16,968 tests) on a 14-core M4 Pro. Karva and pytest-xdist used 14 workers.</small>
    </div>
  </section>
</div>

<div class="home-details">
  <section>
    <h2>Quick start</h2>
    <p>Add Karva to an existing project and run its tests.</p>
    <pre><code>uv add --dev karva
uv run karva test</code></pre>
  </section>
  <section>
    <h2>Guides</h2>
    <div class="guide-links">
      <a href="usage/writing-tests/tests/">Write tests</a>
      <a href="usage/running-tests/filtering/">Select tests</a>
      <a href="usage/fixtures/fixtures/">Use fixtures</a>
      <a href="usage/running-tests/watch/">Run on save</a>
      <a href="usage/writing-tests/snapshots/">Compare snapshots</a>
      <a href="usage/writing-tests/coverage/">Measure coverage</a>
    </div>
  </section>
</div>
