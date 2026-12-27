"""A stand-in for Claude's API, so the chat can be run without a key or a
cent spent (`mock_sites.py` serves it at `/claude/`, for
`POE2_PRICER_CLAUDE_URL`).

It has no mind: a question says what it should do.

- `use NAME {"json": "input"}` on a line of its own calls that tool (more
  lines, more tools). With their answers it says what each one said, so a run
  shows that the app's own numbers came back. `use NAME {...} then say WORDS`
  answers with WORDS instead: an answer that names what the tool found.
- `look up WORDS` searches the web, as Anthropic's own tool does it: the
  search, a page found, and an answer that cites it. Without web search among
  the request's tools it says that it has none. `web search off` in the
  question has the whole request refused while it offers web search, as an
  organisation's that turned it off is.
- `slowly` in the question sends the answer a word at a time, for Stop.
- `refuse`, `no credit`, `busy` give the API's own way of saying so.
- Anything else gets a short answer with a list, a bold word, a skill and a
  debuff in it.

A key that holds `bad` is refused as the API refuses one. The log of requests
never holds a key.
"""

import json
import re
import time

USE = re.compile(r"^use (\w+) ?(\{.*\})?(?: then say (.*?))?\s*$", re.M)
LOOK_UP = re.compile(r"^look up (.+)$", re.M)
PAGE = {"url": "https://www.example.com/patch-notes", "title": "Mock patch notes"}
HELLO = ("Here is what I would do first:\n- Use [[Viper Strike]] on enemies with "
         "[[Withered]]\n- Raise your **cold resistance** by about 20%\nAsk me anything else.")


def texts(content):
    if isinstance(content, str):
        return [content]
    return [b.get("text", "") for b in content if b.get("type") == "text"]


def result_text(block):
    content = block.get("content", "")
    return content if isinstance(content, str) else " ".join(texts(content))


def offers_web(request):
    return any(t.get("name") == "web_search" for t in request.get("tools", []))


def web_answer(request, words):
    if not offers_web(request):
        return [text("I can't search the web here.")]
    number = f"srvtoolu_{len(request['messages'])}"
    return [
        text("Let me look that up."),
        {"type": "server_tool_use", "id": number, "name": "web_search",
         "input": {"query": words}},
        {"type": "web_search_tool_result", "tool_use_id": number, "content": [
            {"type": "web_search_result", **PAGE, "encrypted_content": "sealed",
             "page_age": None}]},
        {**text(f"The notes on {words} say it got stronger."), "citations": [
            {"type": "web_search_result_location", **PAGE, "encrypted_index": "sealed",
             "cited_text": "stronger"}]},
    ]


def to_say(request):
    """What the newest question with words in it wants said after its tools."""
    for m in reversed(request["messages"]):
        said = [u.group(3) for u in USE.finditer("\n".join(texts(m["content"])))]
        if said:
            return " ".join(s for s in said if s)
    return ""


def answer(request):
    """(content blocks, stop reason) for a request's body."""
    last = [m for m in request["messages"] if m["role"] == "user"][-1]["content"]
    results = [b for b in last if isinstance(b, dict) and b.get("type") == "tool_result"]
    question = "\n".join(texts(last))
    if results:
        # A question typed after a stop follows the results: it is newer.
        said = [f"- {'failed' if r.get('is_error') else 'worked'}: {result_text(r)[:220]}"
                for r in results]
        wanted = to_say(request)
        if wanted and not any(r.get("is_error") for r in results):
            return [text(wanted)], "end_turn"
        return [text("\n".join(["The app said:"] + said))], "end_turn"
    if "refuse" in question:
        return [], "refusal"
    look_up = LOOK_UP.search(question)
    if look_up:
        return web_answer(request, look_up.group(1)), "end_turn"
    calls = [
        {"type": "tool_use", "id": f"toolu_{len(request['messages'])}_{i}",
         "name": m.group(1), "input": json.loads(m.group(2) or "{}")}
        for i, m in enumerate(USE.finditer(question))
    ]
    if calls:
        return [text("Let me look.")] + calls, "tool_use"
    return [text(HELLO)], "end_turn"


def text(words):
    return {"type": "text", "text": words}


def events(request):
    """The answer as the events the API streams."""
    content, stop = answer(request)
    size = len(json.dumps(request)) // 4
    yield {"type": "message_start", "message": {
        "id": "msg_mock", "type": "message", "role": "assistant", "model": request["model"],
        "content": [], "stop_reason": None, "stop_sequence": None,
        "usage": {"input_tokens": size, "output_tokens": 0}}}
    for i, block in enumerate(content):
        if block["type"] == "text":
            start = text("")
            deltas = [{"type": "text_delta", "text": w}
                      for w in re.findall(r"\S*\s*", block["text"]) if w]
            deltas += [{"type": "citations_delta", "citation": c}
                       for c in block.get("citations", [])]
        elif block["type"] == "web_search_tool_result":
            # Comes whole, unlike the rest.
            start, deltas = block, []
        else:
            start = {**block, "input": {}}
            deltas = [{"type": "input_json_delta", "partial_json": json.dumps(block["input"])}]
        yield {"type": "content_block_start", "index": i, "content_block": start}
        for d in deltas:
            yield {"type": "content_block_delta", "index": i, "delta": d}
        yield {"type": "content_block_stop", "index": i}
    yield {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
           "usage": {"output_tokens": 200, "server_tool_use": {
               "web_search_requests": sum(b["type"] == "server_tool_use" for b in content),
               "web_fetch_requests": 0}}}
    yield {"type": "message_stop"}


def error(handler, status, kind, message):
    body = json.dumps({"type": "error", "error": {"type": kind, "message": message}}).encode()
    handler.send_response(status)
    handler.send_header("Content-Type", "application/json")
    # The SDK would try a busy answer again by itself, seconds apart.
    handler.send_header("x-should-retry", "false")
    handler.send_header("Content-Length", str(len(body)))
    handler.end_headers()
    handler.wfile.write(body)


def handle(handler, body):
    """Answers `POST /claude/v1/messages`."""
    request = json.loads(body)
    if "bad" in handler.headers.get("Authorization", "bad"):
        return error(handler, 401, "authentication_error", "invalid x-api-key")
    question = json.dumps(request["messages"][-1])
    if "no credit" in question:
        return error(handler, 400, "invalid_request_error",
                     "Your credit balance is too low to access the Anthropic API.")
    if "web search off" in question and offers_web(request):
        return error(handler, 400, "invalid_request_error",
                     "Web search is not enabled for this organization.")
    if "busy" in question:
        return error(handler, 529, "overloaded_error", "Overloaded")
    handler.send_response(200)
    handler.send_header("Content-Type", "text/event-stream")
    handler.send_header("Connection", "close")
    handler.end_headers()
    try:
        for event in events(request):
            data = f"event: {event['type']}\ndata: {json.dumps(event)}\n\n"
            handler.wfile.write(data.encode())
            handler.wfile.flush()
            if "slowly" in question and event["type"] == "content_block_delta":
                time.sleep(0.4)
    except (BrokenPipeError, ConnectionError):
        pass  # Stop was pressed.
    handler.close_connection = True
