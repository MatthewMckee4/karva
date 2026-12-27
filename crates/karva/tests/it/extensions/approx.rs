use insta_cmd::assert_cmd_snapshot;

use crate::common::TestContext;

#[test]
fn approx_comparisons_and_representation() {
    let context = TestContext::with_file(
        "test.py",
        r#"
import math
from decimal import Decimal

import karva
import pytest


def test_approx_default_relative_tolerance():
    actual = 1.0000001
    expected = 1
    assert (actual == karva.approx(expected)) is True
    assert (actual == pytest.approx(expected)) is True


def test_approx_outside_default_relative_tolerance():
    actual = 1.0001
    expected = 1
    assert (actual == karva.approx(expected)) is False
    assert (actual == pytest.approx(expected)) is False


def test_approx_explicit_relative_tolerance():
    actual = 1.0001
    expected = 1
    assert (actual == karva.approx(expected, rel=1e-3)) is True
    assert (actual == pytest.approx(expected, rel=1e-3)) is True


def test_approx_explicit_absolute_tolerance_disables_default_relative():
    actual = 1.00000001
    expected = 1
    assert (actual == karva.approx(expected, abs=1e-12)) is False
    assert (actual == pytest.approx(expected, abs=1e-12)) is False


def test_approx_default_absolute_tolerance_near_zero():
    actual = 1e-13
    expected = 0
    assert (actual == karva.approx(expected)) is True
    assert (actual == pytest.approx(expected)) is True


def test_approx_complex_values():
    actual = complex(1.0000001, 2)
    expected = complex(1, 2)
    assert (actual == karva.approx(expected)) is True
    assert (actual == pytest.approx(expected)) is True


def test_approx_decimal_values():
    actual = Decimal("1.0000001")
    expected = Decimal("1")
    assert (actual == karva.approx(expected)) is True
    assert (actual == pytest.approx(expected)) is True


def test_approx_sequence_values():
    actual = [0.1 + 0.2, 0.6]
    expected = [0.3, 0.6]
    assert (actual == karva.approx(expected)) is True
    assert (actual == pytest.approx(expected)) is True


def test_approx_sequence_length_mismatch():
    actual = [0.3]
    expected = [0.3, 0.6]
    assert (actual == karva.approx(expected)) is False
    assert (actual == pytest.approx(expected)) is False


def test_approx_mapping_values():
    actual = {"x": 0.1 + 0.2}
    expected = {"x": 0.3}
    assert (actual == karva.approx(expected)) is True
    assert (actual == pytest.approx(expected)) is True


def test_approx_mapping_key_mismatch():
    actual = {"y": 0.3}
    expected = {"x": 0.3}
    assert (actual == karva.approx(expected)) is False
    assert (actual == pytest.approx(expected)) is False


def test_approx_nan_is_unequal_by_default():
    actual = math.nan
    expected = math.nan
    assert (actual == karva.approx(expected)) is False
    assert (actual == pytest.approx(expected)) is False


def test_approx_nan_ok_accepts_nan():
    actual = math.nan
    expected = math.nan
    assert (actual == karva.approx(expected, nan_ok=True)) is True
    assert (actual == pytest.approx(expected, nan_ok=True)) is True


def test_approx_same_infinities():
    actual = math.inf
    expected = math.inf
    assert (actual == karva.approx(expected)) is True
    assert (actual == pytest.approx(expected)) is True


def test_approx_opposite_infinities():
    actual = -math.inf
    expected = math.inf
    assert (actual == karva.approx(expected)) is False
    assert (actual == pytest.approx(expected)) is False


def test_approx_equality_works_on_either_side():
    assert karva.approx(0.3) == 0.1 + 0.2
    assert 0.1 + 0.2 == karva.approx(0.3)


def test_approx_representation_includes_tolerance():
    assert repr(karva.approx(0.3)) == "0.3 ± 3.0e-07"
"#,
    );
    assert_cmd_snapshot!(context.command_no_parallel(), @"
    success: true
    exit_code: 0
    ----- stdout -----
        Starting 17 tests across 1 worker
            PASS [TIME] test::test_approx_default_relative_tolerance
            PASS [TIME] test::test_approx_outside_default_relative_tolerance
            PASS [TIME] test::test_approx_explicit_relative_tolerance
            PASS [TIME] test::test_approx_explicit_absolute_tolerance_disables_default_relative
            PASS [TIME] test::test_approx_default_absolute_tolerance_near_zero
            PASS [TIME] test::test_approx_complex_values
            PASS [TIME] test::test_approx_decimal_values
            PASS [TIME] test::test_approx_sequence_values
            PASS [TIME] test::test_approx_sequence_length_mismatch
            PASS [TIME] test::test_approx_mapping_values
            PASS [TIME] test::test_approx_mapping_key_mismatch
            PASS [TIME] test::test_approx_nan_is_unequal_by_default
            PASS [TIME] test::test_approx_nan_ok_accepts_nan
            PASS [TIME] test::test_approx_same_infinities
            PASS [TIME] test::test_approx_opposite_infinities
            PASS [TIME] test::test_approx_equality_works_on_either_side
            PASS [TIME] test::test_approx_representation_includes_tolerance
    ────────────
         Summary [TIME] 17 tests run: 17 passed, 0 skipped

    ----- stderr -----
    ");
}
