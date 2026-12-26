"""A local embedding server that speaks the embeddings API of OpenAI.

Run:  uv run --with fastembed eval/embed_server.py [port] [model]

For the evaluation, so that vector search is measured with a real model
and nothing is sent to a paid service. The model is downloaded once.
"""

import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

from fastembed import TextEmbedding

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 8901
MODEL = sys.argv[2] if len(sys.argv) > 2 else "BAAI/bge-small-en-v1.5"
model = TextEmbedding(MODEL)


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        texts = body["input"] if isinstance(body["input"], list) else [body["input"]]
        vectors = [v.tolist() for v in model.embed(texts, batch_size=32)]
        answer = json.dumps({"data": [{"index": i, "embedding": v} for i, v in enumerate(vectors)]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(answer)))
        self.end_headers()
        self.wfile.write(answer)

    def log_message(self, *args):
        pass


print(f"embedding with {MODEL} on http://127.0.0.1:{PORT}", flush=True)
HTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
