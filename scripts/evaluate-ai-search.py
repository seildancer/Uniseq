"""Compare synthetic candidates. --sqlite-only needs only Python's standard library.
--fts-only also runs LanceDB without downloading a model. The full experiment
requires lancedb, fastembed and a cached model or access to the model hub.
Use --bundled after npm ci in web/ for offline inference with the app weights.
"""
import json
import os
from pathlib import Path
import re
import sqlite3
import sys
from statistics import median
from tempfile import TemporaryDirectory
from time import perf_counter

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / "target" / "ai-eval"
MODEL = "sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2"
os.environ["HF_HOME"] = str(CACHE / "hf")
os.environ["HF_HUB_DISABLE_IMPLICIT_TOKEN"] = "1"
os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
os.environ["HF_HUB_DISABLE_XET"] = "1"


def measure(name, cases, search):
    durations = []
    recall = total = 0
    for case in cases:
        start = perf_counter()
        result = search(case["query"])
        durations.append(1000 * (perf_counter() - start))
        assert "secret" not in result
        expected = set(case["seed_targets"])
        recall += len(expected.intersection(result))
        total += len(expected)
        print(f'  {case["name"]}: {result}')
    print(f"{name} recall@4={recall}/{total} median={median(durations):.2f} ms")


def main():
    fixture = json.loads((ROOT / "tests/fixtures/ai-retrieval.json").read_text(encoding="utf8"))
    rows = [
        {"id": key, "text": text.replace("{{padding}}", "메모 " * 1000)}
        for key, path, text in fixture["notes"] if path.split("/")[0].casefold() != "diary"
    ]
    cases = [case for case in fixture["cases"] if case.get("seed_targets")]
    sql = sqlite3.connect(":memory:")
    sql.execute("CREATE VIRTUAL TABLE notes USING fts5(id UNINDEXED, text)")
    sql.executemany("INSERT INTO notes VALUES (:id, :text)", rows)
    sql.commit()
    size = sql.execute("SELECT page_size * page_count FROM pragma_page_size, pragma_page_count").fetchone()[0]
    print(f"SQLite {size} bytes")

    def fts(query):
        terms = " OR ".join(f'"{term}"' for term in re.findall(r"\w+", query))
        return [r[0] for r in sql.execute("SELECT id FROM notes WHERE notes MATCH ? ORDER BY rank LIMIT 4", (terms,))]

    measure("SQLite FTS5", cases, fts)
    sql.close()
    if "--sqlite-only" in sys.argv:
        return

    import lancedb
    from lancedb.index import FTS

    CACHE.mkdir(exist_ok=True, parents=True)
    modes = ["fts"]
    if "--fts-only" not in sys.argv:
        modes += ["vector", "hybrid"]
        from fastembed import TextEmbedding
        from fastembed.common.model_description import ModelSource, PoolingType

        E5 = "Xenova/multilingual-e5-small"
        TextEmbedding.add_custom_model(E5, PoolingType.MEAN, True, ModelSource(hf=E5),
                                      dim=384, model_file="onnx/model_quantized.onnx")
        overrides = {}
        if "--bundled" in sys.argv:
            E5 = "dragonkue/multilingual-e5-small-ko-v2"
            path = ROOT / "web/node_modules/@jee1/memento-embedding-e5-small-ko-v2/multilingual-e5-small-ko-v2"
            if not (path / "onnx/model_quantized.onnx").is_file():
                raise SystemExit("Install the pinned web dependencies first with npm ci --prefix web")
            TextEmbedding.add_custom_model(E5, PoolingType.MEAN, True, ModelSource(hf=E5),
                                           dim=384, model_file="onnx/model_quantized.onnx")
            overrides = {"specific_model_path": str(path), "local_files_only": True}
        use_e5 = "--e5" in sys.argv or "--bundled" in sys.argv
        model = TextEmbedding(E5 if use_e5 else MODEL, cache_dir=str(CACHE / "models"), threads=2, **overrides)
        start = perf_counter()
        # Keep wiki tags in FTS and the graph. Embed the prose without repeated paths.
        prose = [re.sub(r"\[\[.*?\]\]", "", r["text"]).strip() for r in rows]
        if use_e5:
            prose = ["passage: " + s for s in prose]
        for row, vector in zip(rows, model.embed(prose, batch_size=1), strict=True):
            row["vector"] = vector.tolist()
        print(f"Embedding {len(rows)} notes: {perf_counter() - start:.2f} s")
    with TemporaryDirectory(dir=CACHE) as tmp:
        db = lancedb.connect(tmp)
        table = db.create_table("notes", data=rows)
        table.create_index("text", config=FTS(stem=False, remove_stop_words=False))
        print(f"Lance table + FTS {sum(p.stat().st_size for p in Path(tmp).rglob('*') if p.is_file())} bytes")

        def search(query, kind):
            if kind == "fts":
                request = table.search(query, query_type="fts")
            else:
                vector = next(model.query_embed("query: " + query if use_e5 else query)).tolist()
                if kind == "hybrid":
                    request = table.search(query_type="hybrid").vector(vector).text(query)
                else:
                    request = table.search(vector)
            return [r["id"] for r in request.limit(4).to_list()]

        for kind in modes:
            measure(f"Lance {kind}", cases, lambda q: search(q, kind))
        # A nearest neighbour exists even for an entirely new topic.
        query = next(c["query"] for c in fixture["cases"] if c["name"] == "new-topic")
        if "hybrid" in modes:
            print("Unrelated query, unfiltered hybrid:", search(query, "hybrid"))
        table.update(where="id = 'other'", values={"text": "revisionmarker"})
        assert search("revisionmarker", "fts") == ["other"]
        table.delete("id = 'other'")
        assert not search("revisionmarker", "fts")


if __name__ == "__main__":
    main()
