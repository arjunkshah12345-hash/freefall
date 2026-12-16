# Providers and models

Freefall talks to language models over HTTPS (or HTTP for local servers). Configuration lives in Settings; **API keys are stored in the OS keychain**, not in the JSON config file.

## Provider kinds

Core config supports two wire formats:

| Kind | Protocol | Typical use |
|------|----------|-------------|
| **OpenAI-compatible** | `/v1/chat/completions` (+ `/v1/models` for listing) | Local Ollama/LM Studio, many hosted APIs with a compatible base URL |
| **Anthropic** | `/v1/messages` | Claude models (direct or compatible gateway) |

Presets in Settings map friendly names to `base_url` + provider kind. You can always choose **Custom** and enter your own base URL.

## Free local: Ollama

1. Install [Ollama](https://ollama.com).
2. `ollama pull <model>` — pick a model that supports vision if you rely on screenshots in Default/Careful speed.
3. In Freefall: provider preset **Ollama**, base URL `http://127.0.0.1:11434/v1`, select model, **Test**.

Traffic stays on your machine except for the initial model download in Ollama itself.

## Other local runtimes

Any server that exposes **OpenAI-compatible** `chat/completions` and `models` endpoints works:

- **LM Studio** — enable the local server, copy its `/v1` base URL.
- **llama.cpp server**, **vLLM**, **LocalAI**, etc. — same pattern.

Point Freefall at `http://127.0.0.1:<port>/v1` (or your LAN IP if you accept that risk).

## Hosted services

Use Settings presets or Custom with:

- Your vendor’s API base URL
- API key (keychain)
- Model id from the vendor’s docs

Examples of compatible stacks people use (names for convenience only—check each vendor’s terms and data handling):

- General OpenAI-compatible gateways (OpenRouter, Groq, etc.)
- Anthropic API for Claude
- Gemini and others when exposed through a compatible proxy you control

**Test** sends a tiny completion (`Reply with exactly: ok`) to verify URL, key, and model id.

## Model listing

**List models** calls the provider’s models endpoint and fills the picker. If listing fails, type the model id manually.

## Privacy note

Every turn sends **accessibility text and sometimes screenshots** to the endpoint you configured. Local Ollama keeps that on your PC; cloud APIs send it to that vendor. Freefall does not add its own analytics layer on top.

## Images

Some models reject multimodal requests. The agent retries without images and skips vision for that session if needed. For heavy screenshot use (Careful speed), choose a vision-capable model.

## Anthropic details

Anthropic requests use the Messages API. The agent may attach prompt caching headers on the system prompt to reduce cost on repeated turns (provider-supported).