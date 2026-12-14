# Smart notification evaluation

Synthetic, hand-labelled sets for the parts of #107 that decide when Pebble
interrupts you. No real mail is used.

| File | What | Labels |
|---|---|---|
| `notify_cases.json` | 78 new messages (zh/en) in 10 categories, with what the store would know about each (known sender, VIP, bulk headers, rules…) | the tier a careful person wants in **Smart** mode: `interrupt`, `digest` or `silent` |
| `deadline_cases.json` | 42 mail texts received Wed 2026-12-02 10:00, including past references and dates without a deadline | the local due time, or `null` |
| `awaiting_cases.json` | 24 messages that might be waiting for your reply | whether a nudge is welcome |

## Rules only

The shipped rules are checked on every `cargo test` (`tests/eval_rules.rs`):
no mail may be lost, the categories the rules decide without reading the
mail must be perfect, each category stays within its measured number of
noisy notifications, and accuracy, deadline precision and nudge
precision/recall may not drop below the recorded floors. The full report:

```bash
cargo run -p pebble-notify-eval
```

`report-rules.md` is a snapshot of that report.

## Rules plus a model

Set these in your own terminal (they are never printed or written to the
report), then run with `--model`:

```bash
export PEBBLE_EVAL_ENDPOINT=https://api.example.com   # OpenAI-compatible base URL
export PEBBLE_EVAL_MODEL=model-name
export PEBBLE_EVAL_API_KEY=...                        # optional for local servers
cargo run -p pebble-notify-eval -- --model --out eval-report.md
```

The tool sends the synthetic messages the way the app does: the same
prompt, body preparation, parsing and decision (`triage_model`,
`apply_model_verdict`). It reports:

- **Rules + model**: every candidate answered, however long it took.
- **As shipped**: batches slower than the app's 8 s limit use the rules,
  as in the app.
- Deadlines from the model alone and combined with the rules, filtered as
  the app filters them (the app uses the model's deadline only when the
  rules found none).
- Latency per request and any malformed answers.

Options: `--batch N` (messages per request, default 10; batches over the
app's limit of 20 count as fallback in the "as shipped" row),
`--timeout SECS` (per request, default 60), `--bulk` (also send
newsletters and automated mail to the model, as with "Also check
newsletters" on; off by default, like the app), `--thinking` (leave the
model's thinking on; the app turns it off for triage with
`reasoning_effort: "none"`, and so does this tool by default) and
`--body JSON` (extra request fields). The run exits with an error when no
model request succeeds.

### Recorded runs

| Report | Model | Accuracy | As shipped (8 s) | Median latency |
|---|---|---|---|---|
| `report-deepseek-v4.1-flash.md` | `@cf/deepseek-ai/deepseek-v4.1-flash-1017` on Cloudflare Workers AI | 87% | 87% | 3.5 s |
| `report-deepseek-v4.1-flash-bulk.md` | the same, with `--bulk` | 99% | 99% | 3.7 s |

Rules alone score 65%. With thinking left on, the same model also reached
87%, but its median latency was 12.8 s and 6 of 9 batches missed the 8 s
limit, so only 73% held as shipped. That is why the app turns thinking off
for triage and the briefing summary.
