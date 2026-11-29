# Python parity goldens

These fixtures record the 14.8.0 Python rule extractor and document reader. The 300 extraction cases combine the RAG evaluation corpus with English, Korean, mixed-language, and code inputs. Each expected reply includes node types, triples with evidence and weights, and semantic items.

The parse directory contains HTML and real Office packages with the matching Python worker response for each file. It covers Unicode truncation, blank paragraphs and slides, sparse and empty sheets, and cached formula values. The 50,000-cell workbook also serves as a performance workload.

Python renders the spreadsheet date as `2026-01-15 09:30:00`. Native XLSX may render that typed cell as `2026-01-15T09:30:00` in ISO format. Parity checks should account for that specific cell while comparing the remaining content and metadata.

The capture command is `PYTHONHASHSEED=0 .venv/bin/python -m scripts.gen_native_parity_fixtures` from the repository root. Keep the expected responses frozen when replacing the worker paths.
