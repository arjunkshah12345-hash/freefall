"""OpenAI-compatible stand-in: reads the screen text it is sent and presses the real OK button."""
import http.server, json, re

OK = [None]


class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        last = body["messages"][-1]["content"]
        text = last if isinstance(last, str) else " ".join(p.get("text", "") for p in last)
        print("MODEL SAW:", text, flush=True)
        ok = re.search(r'(\d+) \w+ "OK"', text)
        # Aim at the field by position and at OK by id, to cover both the mouse and native presses.
        field = re.search(r'\d+ textfield .*?@([\d.]+),([\d.]+)', text)
        reply = "look\n"
        if ok and field and "Done so far" not in text:
            # Press OK only on the next turn, and only if the typed text can be read back.
            reply = f'click @{field[1]},{field[2]}\ntype "hello from Freefall"\nlook\n'
        elif 'value="hello from Freefall"' in text:
            reply = f'click {OK[0]}\ndone "Filled in"\n'
        if ok:
            OK[:] = [ok[1]]
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        chunk = {"choices": [{"delta": {"content": reply}}]}
        self.wfile.write(f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode())

    def log_message(self, *_):
        pass

http.server.HTTPServer(("127.0.0.1", 8099), Handler).serve_forever()
