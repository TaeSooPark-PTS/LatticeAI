import json
import sys

import pytest

from scripts import run_real_model_rag_eval as rag

RETRIEVAL = {
    "status": "executed",
    "recall_at_5": 0.99,
    "mrr": 0.90,
    "ndcg_at_10": 0.91,
    "superseded_exclusion_rate": 1.0,
    "workspace_boundary_leaks": 0,
    "workspace_boundary_queries": 32,
    "answerable_queries": 248,
    "vector_channel_matches": 6200,
    "grounding_required_queries": 30,
    "expanded_retrievals": 32,
}
TARGET = {
    "status": "executed",
    "execution_location": "local",
    "claim_support_rate": 1.0,
    "expected_claim_recall": 1.0,
    "citation_precision": 1.0,
    "faithfulness": 1.0,
    "recency_accuracy": 1.0,
    "abstention_accuracy": 1.0,
    "unsupported_claims": 0,
    "valid_citations": 1,
    "fabricated_citations": 0,
    "queries_evaluated": 1,
    "temporal_cases": 0,
    "avg_latency_ms": 20.0,
    "grounding_gate_passed": True,
}


@pytest.mark.parametrize(
    "field,value",
    [
        ("workspace_boundary_leaks", 1),
        ("workspace_boundary_leaks", False),
        ("recall_at_5", "0.99"),
        ("mrr", 0.50),
        ("ndcg_at_10", float("nan")),
        ("status", "invalid"),
    ],
)
def test_retrieval_failures_gate_even_with_no_model_targets(field, value):
    assert rag.gate_errors({**RETRIEVAL, field: value}, [])


@pytest.mark.parametrize(
    "override",
    [
        {"fabricated_citations": 1},
        {"fabricated_citations": None},
        {"queries_evaluated": 0},
        {"faithfulness": 2.0},
        {"status": "unavailable"},
        {"grounding_gate_passed": False},
        {"status": "skipped"},
    ],
)
def test_configured_target_must_execute_with_valid_metrics(override):
    assert rag.gate_errors(RETRIEVAL, [(True, {**TARGET, **override})])


def test_success_requires_complete_reports():
    assert (
        rag.gate_errors(RETRIEVAL, [(True, TARGET), (False, {"status": "skipped"})])
        == []
    )
    assert rag.gate_errors(RETRIEVAL, [(True, {"status": "executed"})])
    assert rag.gate_errors({"status": "executed"}, [])


def test_unset_endpoints_warn_while_retrieval_still_gates(
    tmp_path, capsys, monkeypatch
):
    monkeypatch.delenv("LATTICE_EVAL_LOCAL_ENDPOINT", raising=False)
    monkeypatch.delenv("LATTICE_EVAL_CLOUD_ENDPOINT", raising=False)
    report = tmp_path / "retrieval.json"
    monkeypatch.setattr(sys, "argv", ["eval", "--retrieval-report", str(report)])
    report.write_text(json.dumps(RETRIEVAL))
    assert rag.main() == 0
    output = capsys.readouterr()
    assert "::warning::" in output.err
    assert json.loads(output.out)["gate_errors"] == []
    report.write_text("[]")
    assert rag.main() == 1
    output = capsys.readouterr()
    assert "JSON object" in output.err
