# Decision Surface — Implementation Notes (ExoLlmAI)

Self-contained specification for the System One / decision surface. Everything
needed to finish the implementation is in this document; no other repository or
source tree is required.

Scope:

- `POST /v1/decisions` and `POST /v1/systemone` (inference endpoints)
- `GET /v1/decisions/models` (inference model listing)
- `GET /api/decisions/models` (dashboard listing)
- `PATCH /api/decisions/models/:id` (enable/disable)
- `POST /api/decisions/models/:id/test` (dashboard smoke test)
- `POST /api/decisions/try` (dashboard playground)

## 1. Current state in this repo

### 1.1 Done — `db/src/repository.rs`

These functions already exist and are tested by the workspace baseline. Use
them; do not re-add:

```rust
pub async fn list_decision_models(pool: &SqlitePool) -> Result<Vec<MediaModelRow>>
    // SELECT * FROM media_models WHERE modality = 'decision' ORDER BY priority ASC, id ASC

pub async fn get_decision_model(pool: &SqlitePool, id: i64) -> Result<Option<MediaModelRow>>

pub async fn update_decision_model(pool: &SqlitePool, id: i64, enabled: bool) -> Result<bool>
    // rows_affected() > 0

pub async fn decision_candidate_keys(
    db: &Database, platform: &str, key_id: Option<i64>, model_id: &str,
) -> Result<Vec<CandidateKey>>
    // enabled = 1 AND status IN ('healthy','unknown') ORDER BY RANDOM()
    // custom rows: id = key_id OR (platform='custom' AND same base_url), scope-filtered
    // decrypt failures skipped

pub async fn decision_month_counts_by_model(pool: &SqlitePool) -> Result<Vec<(String, String, i64)>>
    // (platform, model_id, COUNT(*)) WHERE status='ok' AND created_at >= datetime('now','start of month')

pub async fn record_monthly_usage(pool: &SqlitePool, key_id: i64, tokens: i64) -> Result<()>
    // upsert key_monthly_usage (key_id, month "%Y-%m"): requests+1, tokens+n

#[allow(clippy::too_many_arguments)]
pub async fn insert_media_model(
    pool: &SqlitePool, platform: &str, model_id: &str, display_name: &str,
    modality: &str, enabled: bool, quota_label: &str, key_id: Option<i64>,
    meta_json: Option<&str>, source: &str,
) -> Result<i64> // priority = COALESCE(MAX(priority),0)+1, endpoint_scope = ''
```

Existing helpers (same file / `Database` impl):

```rust
pub async fn log_decision_request(
    pool: &SqlitePool, model_id: &str, platform: &str, key_id: Option<i64>,
    status: &str, latency_ms: i64, question_count: i64, input_tokens: i64,
    error: Option<&str>,
) -> Result<()>

pub async fn set_cooldown(pool, platform: &str, model_id: &str, key_id: i64,
    expires_at_ms: i64, source: &str) -> Result<()>
pub async fn list_active_cooldowns(pool) -> Result<Vec<RateLimitCooldownRow>> // expires_at_ms > now
pub async fn clear_cooldown(pool, platform, model_id, key_id) -> Result<bool>
pub async fn key_monthly_usage(pool, key_id: i64) -> Result<Option<KeyMonthlyUsageRow>>
// Database::list_keys() -> Result<Vec<wire::ApiKey>>  (decrypted, includes cooldowns)
// Database::touch_key(id: &str, success: bool, model: Option<&str>) -> Result<()>
```

```rust
pub struct CandidateKey {
    pub id: i64,
    pub secret: String,
    pub base_url: Option<String>,
    pub monthly_request_cap: i64,
    pub monthly_token_cap: i64,
}
```

`MediaModelRow`: `id, platform, model_id, display_name, modality, priority,
enabled: i64, quota_label, key_id: Option<i64>, meta_json: Option<String>,
endpoint_scope, source`.

`AppState`: `db: Arc<Database>`, `providers: Arc<ProviderRegistry>`.

### 1.2 Partial — `server/src/routes/decisions.rs`

The file currently contains a partial implementation (~500 lines) with several
compile errors and behavioral deviations. **Recommended: rewrite the file from
scratch following this document**, keeping only `router()` and the repository
calls. Existing fragments that are salvageable:

- imports/constants/`DecisionRow` + `from_row` (parses `meta_json.contextWindow`)
- `AdapterResult { answers, usage, model_version, truncated }`
- `Usage { input_tokens, output_tokens }`
- `DecisionError { message, status: u16, code: Option<String>, retry_after_ms: Option<i64> }`
- `RetryHintTracker { min_ms, unknown, attempts }` (semantics in §7)
- `router()` with the seven routes listed in the scope
- `error()`, `now_ms()`, `seconds_until_next_month()`, `retry_after_seconds()`

Known defects to remove while rewriting:

- leftover `engines_for` using `block_in_place`/`now_or_never` (delete; use async)
- synthetic fallback rows in `engines_for_state` — **wrong**: no fallback
  registry exists for decisions; empty `media_models` → empty list and a 503
  `no_decision_keys` on inference
- `patch_model` returns a view with zeroed counts — must return the full view
  (key counts + monthly count for that row)
- `v1_models` availability rule — must be `healthyKeyCount > 0`
- `decide` adds `latencyMs` — **remove**; `/v1` responses never include latency
- `decide` Retry-After must use the `decision_retry_after_sec` rules (§10), not
  raw `retry_after_ms`
- loose body parsing (no zod-equivalent validation, no per-question/field checks)
- `tracing::{error, warn}` imported while a local `fn error` exists (ambiguity);
  unused imports: `HashSet`, `HeaderMap`, `HeaderValue` (until retry header),
  `AUTHORIZATION`, `CONTENT_TYPE`, `RedirectPolicy`

Missing entirely (implement per this doc): body parser/validator, `run_decision`
chain, all 13 adapters + `extract_clairic`, `upstream` helper, retry parsers,
budget/cooldown application, `answers_of`/`usage_of`/`checked_decision_result`/
`probability`/`text`/`spread_probabilities` helpers, custom-endpoint helpers.

### 1.3 Files and wiring

- New/rewritten: `server/src/routes/decisions.rs`
- `server/src/routes.rs`: add `pub mod decisions;` and merge
  `decisions::router()` into the app router (same pattern as `search`/`media`).
- No `Cargo.toml` changes needed: `reqwest`, `serde_json`, `chrono`, `axum`
  already available. There is **no `regex` crate** — hand-write the prose retry
  parser (§8).
- Tests: add to the `tests` module in `server/src/lib.rs` (see §13).

## 2. Constants

```rust
const DECISION_MODALITY: &str = "decision";
const FETCH_TIMEOUT_MS: u64 = 30_000;
const RATE_LIMIT_COOLDOWN_MS: i64 = 60_000;          // 1 min default for 429
const BAD_KEY_COOLDOWN_MS: i64 = 3_600_000;          // 1 h for 401/403
const NO_CREDIT_COOLDOWN_MS: i64 = 43_200_000;       // 12 h for 402
const ESTIMATED_TOKENS: i64 = 500;                   // budget headroom
const MAX_RETRY_AFTER_MS: i64 = 86_400_000;          // 24 h cap
const CLAIRIC_MODEL: &str = "@cf/cloudflare/clairic";

const DECISION_PLATFORMS: &[&str] = &[
    "nutrient", "tanod", "silvr", "google", "classifierdev", "halx",
    "aisense", "blockrun", "apinex", "beatapi", "cloudflare", "openrouter",
    "custom",
];

// catalog platforms = all of the above except "custom"
```

`is_clairic(id)` is true only for `"@cf/cloudflare/clairic"` and
`"@cf/cloudflare/clairic-flash"` (bare `"clairic"` is NOT clairic).

## 3. Data model

### 3.1 `media_models` (modality = `'decision'`)

Each row is one selectable decision model. `meta_json` may contain
`{"contextWindow": <number>}`. `key_id` is only meaningful for `custom` rows
(binds the row to one custom endpoint key; siblings sharing the same `base_url`
are also eligible).

### 3.2 `api_keys`

Usable key = `enabled = 1 AND status IN ('healthy','unknown')`.
`model_scope_json`: optional JSON array of model ids. Missing/corrupt/empty →
unscoped. Non-empty → `model_id` must be listed (custom rows only, handled in
`decision_candidate_keys`).

### 3.3 `decision_requests`

Columns: `model_id, platform, key_id, status, latency_ms, question_count,
input_tokens, error`. Log one row per upstream attempt: `status = "ok"` or
`"error"`, `latency_ms` measured around the adapter call, `question_count` =
number of questions (or fields for extraction), `input_tokens` = usage on
success else 0, `error` = failure message on error else NULL.

### 3.4 `key_monthly_usage`

Ledger `(key_id, month "%Y-%m", requests, tokens)`. Decision traffic does not
flow through the chat `requests` table, so every successful call must settle
here via `record_monthly_usage(pool, key.id, usage.input_tokens)`.

### 3.5 Cooldowns

`rate_limit_cooldowns` keyed by `(platform, model_id, key_id)`; active when
`expires_at_ms > now`. Load once per request into a set and skip matching keys.

## 4. HTTP surface

| Method | Path | Notes |
| --- | --- | --- |
| POST | `/v1/decisions` | main inference |
| POST | `/v1/systemone` | alias of the same handler |
| GET | `/v1/decisions/models` | enabled models only |
| GET | `/api/decisions/models` | dashboard list, raw JSON array |
| PATCH | `/api/decisions/models/:id` | `{ "enabled": bool }` |
| POST | `/api/decisions/models/:id/test` | fixed smoke-test question |
| POST | `/api/decisions/try` | free-form single choice question |

No auth middleware on these routes (matches the project's existing `/v1`
compatibility routes). Handlers are async and call the repository directly.

## 5. Request validation — `POST /v1/decisions` and `/v1/systemone`

Body is JSON. Validation mirrors this zod schema:

- `model`: optional string, min length 1
- `state`: **required**, may be any JSON value except `null`; must not be the
  empty string `""`
- `questions`: optional record (object) with 1..=64 entries; each key length
  1..=100; each value an object with:
  - `type`: required, one of `"choice" | "noul" | "score"`
  - `instructions`: required, must not be `null`/missing/`""` (any JSON type is
    allowed; adapters stringify non-strings)
  - `criteria`: optional, any JSON value (no validation)
- `fields`: optional record with 1..=64 entries; each key length 1..=100; each
  value a **strict** object (unknown keys rejected) with:
  - `type`: required, `"text" | "number"`
  - `instructions`: optional string, max length 2000
  - `decimals`: optional integer, 0..=10
  - `unit`: optional string, max length 100

Cross-field rules (check in this order):

1. Both `questions` and `fields` present → 400 `Send either questions or fields`
2. Neither present → 400 `Send either questions or fields`
3. `fields` present but `state` is not a string → 400 `Extraction requires text state`

Validation failure response (status 400):

```json
{ "error": { "message": "Invalid request: <detail>", "type": "invalid_request_error" } }
```

`<detail>` = failing issues formatted as `path: message`, joined by `; `, where
`path` is dot-joined (empty path → `body`). Example:
`Invalid request: questions.answer.type: Invalid enum value`.

`fields` is the extraction mode flag; it is mutually exclusive with `questions`
and only Cloudflare Clairic models serve it.

## 6. `run_decision` chain

Suggested shape:

```rust
struct RunOutcome { response: DecisionResponse, latency_ms: i64 }

async fn run_decision(
    state: &AppState,
    body: DecisionBody,
    pin_row: Option<i64>,
    model_pin: Option<String>,   // None or Some("auto") = automatic
) -> Result<RunOutcome, DecisionError>
```

`DecisionBody`: parsed/validated request with ordered `Vec<(String, Question)>`
and `Vec<(String, Field)>` (do NOT rely on `serde_json::Map` ordering).

### 6.1 Candidate selection

```
rows = repository::list_decision_models(pool)          // priority asc, id asc
extraction = body.fields.is_some()
candidates = rows.filter(enabled)
                 .filter(|r| adapter_supported(&r.platform))
                 .filter(|r| is_clairic(Some(&r.model_id)) == extraction)

if let Some(id) = pin_row {
    chain = [candidates.find(|r| r.id == id)]
        else -> 400 "Decision model is unavailable or turned off"
} else if model_pin.is_none() || model_pin == "auto" {
    chain = candidates
} else {
    m = model_pin
    chain = candidates.filter(|r| r.model_id == m)
    if chain.is_empty() {
        if rows.iter().any(|r| r.model_id == m) {
            -> 400 "Decision model '{m}' is turned off. Turn it on from Models → Decision, or use 'auto'."
        } else {
            -> 400 "Unknown decision model '{m}'. Use 'auto' or a model id from GET /v1/decisions/models."
        }
    }
}
```

Service-level guards (before iteration):

- `extraction && body.questions.is_some()` → 400 `Send fields or questions, not both`
- `!extraction && is_clairic(model_pin)` → 400 `Clairic requires fields, not questions`
- `extraction && model_pin is a concrete id && !is_clairic(model_pin)` → 400
  `This model does not support extraction fields`

### 6.2 Iteration

```
client = reqwest::Client::builder()
    .timeout(Duration::from_millis(FETCH_TIMEOUT_MS))
    .redirect(RedirectPolicy::none())
    .build()

cooldowns = active (platform, model_id, key_id) set   // list_active_cooldowns once
hints = RetryHintTracker::new()
attempted = 0
last_error: Option<DecisionError> = None

for row in chain:
    // Fetched once per row in random order (repository::decision_candidate_keys).
    candidates = decision_candidate_keys(db, row.platform, row.key_id, row.model_id)
    tried = HashSet::new()
    loop {
        remaining = candidates.filter(|k| !tried.contains(k.id)
                        && !cooldowns.contains((row.platform, row.model_id, k.id)))
        if remaining.is_empty() { break }        // next model row
        allowed = remaining.filter(|k| !budget_blocked(k))  // §10
        if allowed.is_empty() {
            // Every remaining key is over its monthly cap. Not an attempt:
            // no decision_requests row, attempted is NOT incremented.
            last_error = DecisionError { "Monthly key budget exhausted", 429,
                  code: "quota_exceeded", retry_after_ms: None }
            hints.record(429, Some(seconds_until_next_month() * 1000))
            break                                // next model row
        }
        key = allowed.first()                    // random order already
        tried.insert(key.id)
        attempted += 1
        started = Instant::now()

        result = if extraction { extract_clairic(row, key, body, client) }
                 else          { call_adapter(row, key, body, client) }

        match result:
        Ok(res):
            log_ok(row, key, started, res.usage.input_tokens, question_count)
            record_monthly_usage(pool, key.id, res.usage.input_tokens)
            touch_key(pool, &key.id.to_string(), true, Some(&row.model_id))
            return Ok(RunOutcome { response: { row.model_id, row.platform,
                     res.answers, res.usage, res.model_version, res.truncated },
                     latency_ms: started.elapsed().as_millis() as i64 })
        Err(err):
            log_failure(row, key, started, &err)
            match err.status:
                401 | 403 -> set_cooldown(..., BAD_KEY_COOLDOWN_MS, "bad_key")
                402       -> set_cooldown(..., NO_CREDIT_COOLDOWN_MS, "credit")
                429       -> set_cooldown(..., err.retry_after_ms
                                 .unwrap_or(RATE_LIMIT_COOLDOWN_MS), "heuristic")
                _         -> {}
            hints.record(err.status, err.retry_after_ms)
            retryable = matches!(err.status, 401 | 402 | 403 | 429)
            last_error = Some(err)
            if !retryable { break }             // 400/422 -> next model row
```

### 6.3 Final errors

```
if attempted == 0 && last_error.is_none() {
    any_usable = chain.iter().any(|row| has_usable_key(pool, &row.platform))
    // has_usable_key: any enabled key of that platform with status healthy|unknown.
    // Quirk: for custom rows this checks platform "custom", not the bound key.
    if any_usable {
        -> 429 "Every decision key is cooling down (rate limited or rejected). Try again later."
           code "decision_keys_cooling_down"
    } else {
        -> 503 "No decision model is available. Add a Cloudflare or OpenRouter key on the Keys page."
           code "no_decision_keys"
    }
}

// 422 is folded into 400 at this boundary; only 400/422/429 pass through.
status = match last_error.status {
    429 => 429,
    400 | 422 => 400,
    _ => 502,
}
message = match last_error {
    Some(e) => format!("All decision models failed (last: {})", first_160_chars(e.message)),
    None    => "All decision models failed (no usable keys)".into(),
}
retry_after_ms = if status == 429 { hints.retry_after_ms() } else { None }
code = last_error.code
-> DecisionError { message, status, code, retry_after_ms }
```

`RetryHintTracker`:

```rust
record(status, retry_after_ms):
    attempts += 1
    if status != 429 || retry_after_ms.is_none() { unknown = true; return }
    min_ms = Some(min(min_ms, retry_after_ms))

retry_after_ms():
    if attempts == 0 || unknown { None } else { min_ms }
```

Semantics: a retry hint is only emitted when **every** recorded failure was a
429 that stated a delay; then the smallest delay wins.

## 7. Shared helpers

Question representation after parsing:

```rust
enum QType { Choice, Noul, Score }        // "choice" | "noul" | "score"
enum FType { Text, Number }               // "text" | "number"

struct Question { qtype: QType, instructions: Value, criteria: Option<Value> }
struct Field { ftype: FType, instructions: Option<String>, decimals: Option<u32>, unit: Option<String> }

struct DecisionBody {
    model: Option<String>,
    state: Value,
    questions: Vec<(String, Question)>,   // insertion order preserved
    fields: Vec<(String, Field)>,         // insertion order preserved
}
```

Building JSON bodies from parsed questions: emit an object `{ id: { "type": ..., "instructions": ..., ["criteria": ...] } }`; `criteria` is omitted when `None` and kept (even `null`) when `Some`.

Helpers:

```rust
fn text(v: &Value) -> String
    // Value::String(s) => s.clone(); other => serde_json::to_string(other).unwrap_or_default()
    // (JSON null => "null". "undefined" cannot occur in parsed JSON.)

fn text_or_empty(v: Option<&Value>) -> String    // None => ""

fn probability(v: &Value) -> Option<f64>
    // as_f64() where finite && (0.0..=1.0).contains

fn is_truthy(v: &Value) -> bool
    // false for Null, Bool(false), Number(0), String(""); true otherwise.
    // Used for "error truthy" checks (absent => false).

fn answers_of(raw: Option<&Value>, platform: &str) -> Result<Value, DecisionError>
    // Some(Value::Object(m)) => Ok(Value::Object(m.clone()))
    // anything else => Err(502, "{platform} returned no answers")

fn usage_of(raw: Option<&Value>) -> Usage
    // u = raw as object else empty; input_tokens = i64 from u["input_tokens"] if number else 0;
    // output_tokens likewise for u["output_tokens"].
```

`checked_decision_result(raw, platform, expected_model, questions) -> Result<AdapterResult, DecisionError>`:

```
json = raw as object; if not an object, OR is_truthy(json["error"]),
   OR json["model"] as string != expected_model
   -> 502 "{platform} returned a different model or an error"
answers = answers_of(json.get("answers"), platform)?
for (id, q) in questions:
    a = answers[id] as object; if missing OR a["type"] != q.qtype.as_str()
        -> 502 "{platform} omitted a typed answer"
    match q.qtype:
        Choice => a["choice"] is string AND q.criteria is Some(object)
                  AND that object contains key a["choice"]
        Noul   => probability(a["noul"]).is_some()
        Score  => a["score"] is number AND finite
    if not satisfied -> 502 "{platform} returned an invalid answer"
AdapterResult {
    answers: Value::Object(answers),
    usage: usage_of(json.get("usage")),
    model_version: json["model_version"].as_str().map(String::from),
    truncated: None,
}
```

Custom-endpoint helpers:

```rust
fn custom_decision_choices(id: &str, q: &Question) -> Result<Vec<String>, DecisionError>
    // Choice:
    //   q.criteria must be Some(object)     else 400 "Custom decision question '{id}' needs a criteria map of options"
    //   keys (must be non-empty)            else 400 "Custom decision question '{id}' needs at least one option"
    // Noul:   ["yes", "no"]
    // Score:  q.criteria must be Some(array) and non-empty
    //                                     else 400 "Custom decision question '{id}' needs an ordered criteria array of score levels"
    //         => ["0", "1", ..., n-1]

fn custom_decision_confidence(json: &Value) -> Result<f64, DecisionError>
    // json["confidence"] absent => 1.0
    // else must be number, finite, 0..=1; otherwise
    //   502 "custom decision endpoint returned an invalid confidence"

fn spread_probabilities(options: &[String], chosen: &str, confidence: f64) -> Value
    // options.len() == 1 => { chosen: 1 }
    // rest = round(((1.0 - confidence) / (options.len() - 1) as f64) * 1e6) / 1e6
    // { option: if option == chosen { confidence } else { rest } }

fn custom_decision_answer(id: &str, q: &Question, json: Option<&Value>)
    -> Result<Value, DecisionError>
    // json missing/not object/array, OR "error" key present (even null) =>
    //   502 "custom decision endpoint returned an error or no answer"
    // decision = json["decision"]: string as-is, or finite number stringified; else fail
    // if decision is None or empty =>
    //   502 "custom decision endpoint returned no decision for '{id}'"
    // confidence = custom_decision_confidence(json)?
    // reasoning = {"reasoning": s} only when json["reasoning"] is a non-empty string
    // Choice:
    //   choices = custom_decision_choices(id, q)?
    //   if !choices.contains(decision) =>
    //     502 "custom decision endpoint returned '{decision}' for '{id}', which is not one of its options"
    //   { type: "choice", choice: decision,
    //     probabilities: spread_probabilities(&choices, decision, confidence),
    //     confidence, ...reasoning }
    // Noul:
    //   decision must be "yes" | "no"
    //     else 502 "custom decision endpoint returned '{decision}' for '{id}', expected 'yes' or 'no'"
    //   { type: "noul", noul: if decision == "yes" { confidence } else { 1.0 - confidence },
    //     confidence, ...reasoning }
    // Score:
    //   levels = custom_decision_choices(id, q)?
    //   score = decision.trim().parse::<f64>() (JS Number semantics);
    //   require finite, integer (fract() == 0), 0 <= score < levels.len()
    //     else 502 "custom decision endpoint returned '{decision}' for '{id}', expected a level 0–{levels.len()-1}"
    //   { type: "score", score: integer,
    //     probabilities: spread_probabilities(&levels, &score_string, confidence),
    //     confidence, ...reasoning }

fn cloudflare_key(secret: &str) -> Result<(String, String), DecisionError>
    // split at first ':': (account_id, token); no ':' =>
    //   401 'Cloudflare key must be in format "account_id:api_token"'
```

### 7.1 `upstream` helper

```rust
async fn upstream(client: &Client, platform: &str, url: &str, req: RequestBuilder)
    -> Result<Value, DecisionError>
```

- Send the request (client already has 30 s timeout and no redirects).
- Transport error → `DecisionError { message: format!("{platform} request failed: {e}"), status: 502 }`.
- Non-2xx response: read the `retry-after` header string **before** consuming the body.
  - `platform` is `"silvr"` or `"nutrient"`: drop the body and return status = upstream status,
    message = `"SilvR decision request failed ({status})"` / `"Nutrient decision request failed ({status})"`,
    `retry_after_ms = parse_retry_after_ms(header)` (header only).
  - any other platform: read body text, message = `"{platform} {status}: {first 200 chars}"`,
    `retry_after_ms = parse_retry_after_ms(header) ?? stated_body_retry_ms(text)`.
- 2xx: parse JSON; parse failure → 502 `"{platform} returned invalid JSON"`.

(`silvr`/`nutrient` intentionally never inspect the error body.)

## 8. Adapters

```rust
async fn call_adapter(
    row: &DecisionRow, key: &CandidateKey, body: &DecisionBody, client: &Client,
) -> Result<AdapterResult, DecisionError>
```

All requests are `POST` with `Content-Type: application/json` and no redirects.
Auth header is `Authorization: Bearer <key.secret>` where noted.
`E` denotes `DecisionError`; below `→` means "return Err(...)".

Base URLs:

```rust
const SILVR_BASE_URL: &str = "https://api.silvrai.net/v1";
const APINEX_BASE_URL: &str = "https://api.apinex.bond/v1";
const BLOCKRUN_BASE_URL: &str = "https://api.blockrun.ai/v1";
const BEATAPI_BASE_URL: &str = "https://api.beatapi.io/v1";
```

### 8.1 `nutrient`

- `model_id` not in `["nutrient-document-decision", "nutrient-systemone"]` → 400 `Unsupported Nutrient decision model`.
- POST `https://api.nutrient.io/ai/v1/systemone`, Bearer, body
  `{ model, state, questions }` (questions verbatim).
- `checked_decision_result(json, "nutrient", model_id, questions)`.

### 8.2 `tanod`

Gates (in order):

1. `model_id != "nli-deberta-v3-xsmall"` OR `state` is not a string OR
   `questions.len() != 1` → 400 `Tanod takes one English choice question about text`.
2. The single question must have `qtype == Choice`, `criteria == Some(object)`
   (not array), and `instructions` is a string → 400 `Tanod requires named choice criteria`.
3. Every criteria value must be `null` or a string → 400 `Tanod criteria must be text labels`.

Labels: for each `(k, v)` in criteria order: label = `"{k}: {v}"` when `v` is a
non-empty string, otherwise `"{k}"`.

Zero-shot classification call (`tanod_labels` equivalent):

1. Validation: `state` non-empty and `state.chars().count() <= 2000`;
   `labels.len()` in `2..=10`; every label non-empty and `<= 100` chars; all
   labels distinct → otherwise 400
   `Tanod supports 2–10 distinct labels and up to 2,000 characters`.
2. `template = (if instructions.trim() non-empty { instructions.trim() + " " } else { "" })
   + "This example is about {}."`;
   `template.chars().count() > 200` OR `instructions.contains("{}")` →
   400 `Unsupported Tanod question instructions`.
3. POST `https://tanod.dev/v1/classify/zero-shot` with headers `X-Tanod-Free: 1`,
   `Content-Type: application/json`, body
   `{ text: state, labels, hypothesis_template: template, multi_label: true }`.
4. Non-2xx → status = if upstream == 402 { 429 } else { upstream },
   message `"Tanod free endpoint returned HTTP {status}"` (body dropped).
5. Response must have `model.source == "cross-encoder/nli-deberta-v3-xsmall"`
   and `labels` array with `len == labels.len()` → otherwise 502
   `Unexpected Tanod decision model or shape`.
6. Each response label entry: `label` is one of the requested labels, no
   duplicates in the response, `score` number finite in `0..=1` → otherwise 502
   `Malformed Tanod label scores`. Returns map label → score.

Ranking and answer:

- `ranked = criteria keys paired with scores.get(labels[i])`, sorted by score
  descending (stable: equal scores keep criteria order).
- `total = sum(scores)`; `total <= 0` → 502 `Tanod returned no label evidence`.
- Answer: `{ <id>: { type: "choice", choice: ranked[0].key,
  confidence: ranked[0].score,
  probabilities: { k: score / total for (k, score) in ranked } } }`,
  usage `0/0`.
- Validation errors keep their own status (400 etc.); Tanod HTTP errors keep
  mapped status; everything else default 502.

### 8.3 `silvr`

- `model_id != "gemini-decision-1"` → 400 `Unsupported SilvR decision model`.
- Every question must be `Noul` → otherwise 400
  `SilvR decisions currently support noul predicate questions only`.
- `qtext(v)` = string or `JSON.stringify(v) ?? ""`.
- Request questions: `[{ name: id, type: "predicate",
  instructions: qtext(instructions) + (criteria present ? "\nCriteria: " + qtext(criteria) : "") }]`.
- POST `https://api.silvrai.net/v1/decisions`, Bearer, body
  `{ model, input: text(state), questions }`.
- Validate response: not object OR error truthy OR `model != model_id` OR
  `answers` not array OR `answers.len() != questions.len()` OR
  `usage.input_tokens` not finite number `>= 0` OR `usage.output_tokens != 0`
  → 502 `SilvR returned an invalid or substituted decision response`.
- Per answer: `name` string, known question id, not duplicate, `type == "predicate"`,
  `probability` finite number in `0..=1` → otherwise 502
  `SilvR returned an invalid or duplicate predicate answer`.
- Answers: `{ name: { type: "noul", noul: probability } }`;
  usage `{ input_tokens: usage.input_tokens, output_tokens: 0 }`.

### 8.4 `google`

- `model_id != "gemini-decision-1"` → 400 `Unsupported Google decision model`.
- POST `https://generativelanguage.googleapis.com/v1beta/decisions`, header
  `x-goog-api-key: <key.secret>` (no Bearer), body
  `{ model, input: if state is string { state } else { JSON string of state }, questions }`.
- Validate: not object OR error truthy OR (`model` present AND `model != model_id`)
  OR `usage.total_input_tokens` not finite number `>= 0` OR
  `usage.total_output_tokens != 0` → 502 `Google returned an invalid decision response`.
- Synthesize `{ model: model_id, answers, usage: { input_tokens: total_input_tokens,
  output_tokens: 0 } }` (carry `model_version` if present) and run
  `checked_decision_result(..., "google", model_id, questions)`.
- Every returned answer must have `confidence` a finite number in `0..=1` →
  otherwise 502 `Google returned an invalid decision confidence`.
  Note: `checked_decision_result`'s answer validation does not check
  `confidence`; this loop adds it.

### 8.5 `classifierdev`

- `model_id != "jev-latest"` → 400 `Unsupported classifier.dev model`.
- POST `https://classifier.dev/v1/systemone`, headers `Content-Type: application/json`
  and `X-Classifier-Share-Data: false` (no auth), body
  `{ model: "jev-latest", state, questions, share_data: false }`.
- Expected model identity is the pinned version string `"jev-1.13.0"`, NOT
  `"jev-latest"`: `checked_decision_result(json, "classifierdev", "jev-1.13.0", questions)`.
- Returned `AdapterResult.model_version = Some("jev-1.13.0")` always.

### 8.6 `halx`

- `model_id != "THX-01"` → 400 `Unsupported HAL-X model`.
- Request questions mapping: for each `(id, q)`:
  `{ type: q.qtype, question: if instructions is string { instructions } else { JSON string },
     [criteria: q.criteria when present] }` — `instructions` becomes `question`.
- POST `https://api.hal-x.ai/v1/systemone` (no auth), body
  `{ model: "THX-01", state: string or JSON string, questions }`.
- `checked_decision_result(json, "halx", model_id, questions)`.

### 8.7 `aisense`

- `model_id` not in `["clef", "nimble", "tev1"]` → 400 `Unsupported AI SENSE model`.
- `state` in body: if `state` is an object (and not array) use as-is, else
  `{ "message": state }`.
- POST `https://aisenseapi.com/services/v1/decide` (no auth), body
  `{ model, state, questions }` (questions verbatim).
- `checked_decision_result(json, "aisense", model_id, questions)`.

### 8.8 `blockrun`

- `model_id != "gpt-6-luna"` → 400 `Unsupported BlockRun free decision model`.
- Map questions (order preserved):
  - `Noul` → `{ name, type: "predicate", instructions: text(instructions)
    + (criteria present ? "\nCriteria: " + text(criteria) : "") }`
  - `Choice` → `criteria` must be `Some(object)` (not array) →
    400 `BlockRun choice requires a criteria map`;
    `choices = criteria entries as { value: key, description: if v == null { key } else { text(v) } }`;
    empty choices → 400 `BlockRun choice requires options`;
    `{ name, type: "choice", instructions: text(instructions), choices }`
  - `Score` → `criteria` must be `Some(array)` non-empty →
    400 `BlockRun score requires an ordered criteria array`;
    `levels = criteria.map((level, i) => { label: i.to_string(), description: text(level) })`;
    `{ name, type: "score", instructions: text(instructions), levels }`
- POST `${BLOCKRUN_BASE_URL}/decisions`, Bearer, body
  `{ model, input: text(state), questions }`.
- Validate response: not object OR error truthy OR
  `model` (stringified) not in `[model_id, "openai/" + model_id]` OR
  `answers` not array → 502
  `blockrun returned an error, invalid answers or a different decision model`.
- Per answer (collect into map, order irrelevant):
  - non-object → 502 `blockrun returned an invalid answer`
  - `name` not string / unknown question / duplicate → 502
    `blockrun returned an unexpected or duplicate answer`
  - `Noul`: `type == "predicate"` and probability(`probability`) →
    answer `{ type: "noul", noul: probability }`; otherwise 502
    `blockrun returned an invalid predicate`
  - Typed (`Choice` / `Score`): must have `type == q.qtype`,
    probability(`confidence`), and `probabilities` array → otherwise 502
    `blockrun returned an invalid typed answer`
  - `allowed` = for Choice: criteria object keys; for Score: `["0", "1", ..., n-1"]`.
    Each probabilities entry: object, `value` is string or number,
    `String(value)` in `allowed`, no duplicate values, `probability` in `0..=1`
    → otherwise 502 `blockrun returned invalid answer probabilities`.
    `probabilities.len() != allowed.len()` → 502 `blockrun omitted answer probabilities`
  - Range: Choice → `choice` string in allowed; Score → `score` finite number,
    `0 <= score <= allowed.len() - 1` → otherwise 502
    `blockrun returned an out-of-range answer`
  - Answer: `{ type: q.qtype, <qtype>: raw field, probabilities: map, confidence }`
- `answers.len() != questions.len()` → 502 `blockrun omitted requested answers`.
- Usage: `usage_of(json.usage)`.

### 8.9 `apinex`

- POST `${APINEX_BASE_URL}/decisions`, Bearer, body `{ model, state, questions }`.
- Not object OR error truthy OR `model != model_id` → 502
  `apinex returned an error or a different decision model`.
- `answers = answers_of(json.answers, "apinex")`.
- Per question: answer exists, `answer.type == q.qtype`, and:
  - Choice: `answer.choice` is a string
  - Noul: `answer.noul` is a finite number
  - Score: `answer.score` is a finite number
  → otherwise 502 `apinex returned a missing or invalid typed answer`.
- No `checked_decision_result`; usage = `usage_of(json.usage)`.
- `model_id` is **not** validated against a fixed list.

### 8.10 `beatapi`

Identical to `apinex` except:

- URL: `${BEATAPI_BASE_URL}/systemone`
- Messages: `beatapi returned an error or a different decision model` and
  `beatapi returned a missing or invalid typed answer`

### 8.11 `cloudflare` (questions mode)

- `cloudflare_key(key.secret)?` → `(account_id, token)` (401 on invalid format).
- `selector = model_id.rsplit('/').next().unwrap_or(model_id)`
  (the body's `model` field is only this selector; the URL uses the full model id).
- POST
  `https://api.cloudflare.com/client/v4/accounts/{urlencoded(account_id)}/ai/run/{model_id}`,
  Bearer token, body `{ model: selector, state, questions }`.
- This project intentionally does **not** implement Cloudflare neuron metering
  on the decision path; call upstream directly.
- Response: `success == false` (or missing `result`) → 502
  `"cloudflare: " + errors[0].message` (or `"cloudflare: no result"` when absent).
- Answers = `answers_of(result.answers, "cloudflare")`;
  usage = `usage_of(result.usage)`.
- No model-id gating; any cloudflare decision model row can use this adapter.

### 8.12 `extract_clairic` (extraction mode)

Run instead of `call_adapter` when `body.fields` is present.

- `cloudflare_key` as above.
- Payload: `{ ["model": "clairic"] only when model_id == CLAIRIC_MODEL,
  state, fields }` — i.e. the `clairic-flash` id sends no model field.
- POST same Cloudflare URL (full `model_id` in path), Bearer token.
- Response: `success != true` OR `result` missing OR
  `result.model != model_id.rsplit('/').next()` → 502
  `cloudflare returned an invalid Clairic result`.
- `answers = answers_of(result.answers, "cloudflare")`;
  `usage = usage_of(result.usage)`;
  `truncated = Some(result.truncated == true)`.
- Per field: answer exists, `a.type == field.ftype`, `"value"` key present,
  and either `value == null`, or:
  - `Text`: `value` is a string
  - `Number`: `value` is a finite number
  → otherwise 502 `cloudflare returned an invalid extraction field`.

### 8.13 `openrouter`

- POST `https://openrouter.ai/api/alpha/decisions`, Bearer, headers
  `HTTP-Referer: http://localhost:3001`, `X-Title: ExoLlmAI` (cosmetic
  attribution header), body `{ model, state, questions }`.
- Response error field truthy → 502 `"openrouter: " + error.message` (or
  `"openrouter: error"` when message absent).
- `answers = answers_of(json.answers, "openrouter")`, usage = `usage_of(json.usage)`.
- No model-identity validation.

### 8.14 `custom`

- `key.base_url` must be `Some(non-empty)`; trim trailing `/` → otherwise 502
  `custom decision endpoint has no base URL`.
- `state_text = if state is string { state } else { text(state) }`.
- For each question `(id, q)` **in order**:
  1. `choices = custom_decision_choices(id, q)?` (errors are 400 as specified)
  2. `instructions = if q.instructions is string { .. } else { text(..) }`
  3. `prompt = if state_text non-empty { "{instructions}\n\nState: {state_text}" }
     else { instructions }`
  4. POST `"{base_url}/decide"`, Bearer, body
     `{ model: model_id, prompt, choices, context: state (raw JSON) }`.
     Transport errors propagate; non-2xx uses `upstream` rules for platform `"custom"`.
  5. `usage = usage_of(json.usage)`; accumulate input/output tokens.
  6. `answers[id] = custom_decision_answer(id, q, json)?`
- Final AdapterResult: `answers` object, usage = accumulated totals.
- One upstream call per question, even for `Noul` (2 choices) and `Score`.

## 9. Retry parsing

`MAX_RETRY_AFTER_MS` = 24 h. Two entry points:

```rust
fn clamp_retry_ms(ms: f64) -> Option<i64>
    // !finite or < 0 => None; else Some(min(ms, 24h) as i64)

fn parse_retry_after_ms(value: Option<&str>) -> Option<i64>
    // None/blank => None
    // trimmed matches ^\d+(\.\d+)?$  => Some(min(round(secs * 1000), 24h))
    // else parse as HTTP date (chrono: rfc2822, then rfc3339)
    //   => Some(min(max(0, when - now), 24h))
    // else None
```

`stated_body_retry_ms(text: &str) -> Option<i64>`:

1. Try `serde_json::from_str::<Value>(text)`; on success return
   `parse_stated_retry_ms(&value)`.
2. On JSON parse failure return `parse_stated_retry_ms(&Value::String(text))`.

`parse_stated_retry_ms(body: &Value) -> Option<i64>`:

1. If `body` is not a string: `find_stated_delay_ms(body, 0)`; if found, return it.
2. `text` = the string itself, or `serde_json::to_string(body)`.
3. Prose scan (hand-written, no regex). Find the first case-insensitive
   occurrence of `try again` or `retry`; require at least one whitespace, then
   `in` or `after` (case-insensitive), then whitespace, then a duration list:
   - duration part: `\d+(\.\d+)?` optionally followed by whitespace and an
     alphabetic unit.
   - parts are separated by whitespace and parsed left to right;
   - unit map (lowercase): `ms`=1; `s`,`sec`,`secs`,`second`,`seconds`=1000;
     `m`,`min`,`mins`,`minute`,`minutes`=60000; `h`,`hour`,`hours`=3600000;
   - on the first part whose unit is missing from the map, stop (do not fail);
   - total = sum(amount × unit); if at least one part parsed, return
     `clamp_retry_ms(total)`. No match → None.
4. `find_stated_delay_ms(node, depth)`:
   - `depth > 6` or non-object/non-array → None.
   - array: recurse into each item at `depth + 1`; return first `Some`.
   - object: iterate entries; normalize key = lowercase with `_` and `-`
     removed; when normalized key is `retrydelay`, `retryafter`, or
     `retryafterseconds`:
     - string value, trimmed: if it matches `^\d+(\.\d+)?s$` (protobuf
       duration) or `^\d+(\.\d+)?$` (bare seconds) → `clamp(secs × 1000)`.
     - number value → `clamp(value × 1000)`.
     - If no value parsed, fall through to recursion.
   - then recurse into the value at `depth + 1`; return first `Some`.

`RetryHintTracker` is defined in §6.3. `retry_after_seconds(ms)` =
`max(1, ceil(ms / 1000))`.

## 10. Budget and cooldown rules

### 10.1 Monthly budget

```rust
async fn budget_blocked(pool, key: &CandidateKey) -> bool
    // caps <= 0 for both => false
    // usage = repository::key_monthly_usage(pool, key.id) (current month; absent => 0/0)
    // blocked when:
    //   key.monthly_request_cap > 0 && usage.requests >= cap
    //   || key.monthly_token_cap > 0
    //      && (usage.tokens >= cap || usage.tokens + ESTIMATED_TOKENS > cap)
```

Applied as described in §6.2: it filters the candidate set for the current
reservation; when every remaining key is blocked, record a 429
`Monthly key budget exhausted` (code `quota_exceeded`, no `retry_after_ms` on
the error itself) plus a hint of `seconds_until_next_month() * 1000`, and move
to the next model row. No `decision_requests` row is logged for this case.

### 10.2 Cooldowns

Load `list_active_cooldowns` once per request into a set keyed by
`(platform, model_id, key_id)`. After each failed attempt:

| Upstream status | Cooldown | `source` |
| --- | --- | --- |
| 401, 403 | `BAD_KEY_COOLDOWN_MS` (1 h) | `"heuristic"` |
| 402 | `NO_CREDIT_COOLDOWN_MS` (12 h) | `"credit"` |
| 429 | `err.retry_after_ms` else `RATE_LIMIT_COOLDOWN_MS` (60 s) | `"heuristic"` |
| anything else | no cooldown | — |

`repository::set_cooldown(pool, platform, model_id, key_id, expires_at_ms, source)`
upserts unconditionally in this project (no authoritative-vs-heuristic
downgrade guard; accepted simplification).

Statuses 400 and 422 never set cooldowns and break out of the key loop for that
row (next model). All other statuses keep trying other keys of the row until
candidates are exhausted.

## 11. Logging and response envelopes

### 11.1 Per-attempt logging

For every adapter call (success or failure):

```rust
repository::log_decision_request(
    pool,
    &row.model_id,
    &row.platform,
    Some(key.id),
    "ok" | "error",
    latency_ms,                       // measured around the adapter call
    question_count,                   // questions.len() or fields.len()
    input_tokens,                     // usage.input_tokens on ok, else 0
    error_message,                    // Some(message truncated to 300 chars) on error
).await                            // best-effort: ignore errors
```

On success, after logging:

```rust
repository::record_monthly_usage(pool, key.id, usage.input_tokens).await  // best-effort
repository::touch_key(pool, &key.id.to_string(), true, Some(&row.model_id)).await // best-effort
```

No budget-alert hook exists in this project; do not add one.

### 11.2 `POST /v1/decisions` and `/v1/systemone`

Success (200):

```json
{
  "object": "decision",
  "model": "<row.model_id>",
  "provider": "<row.platform>",
  "answers": { "<id>": { ... } },
  "usage": { "input_tokens": 0, "output_tokens": 0 },
  "model_version": "optional",
  "truncated": true
}
```

- `model_version` only when present; `truncated` only when present (Clairic).
- Never include `latencyMs`.

Validation failure (400), produced before any chain work:

```json
{ "error": { "message": "Invalid request: <detail>", "type": "invalid_request_error" } }
```

Chain/service failure:

- `Retry-After` header: `decision_retry_after_sec(err)`:
  - `err.retry_after_ms` present → `max(1, ceil(ms / 1000))`
  - else `err.code == "quota_exceeded"` → `seconds_until_next_month()`
  - else no header
- Body:

```json
{
  "error": {
    "message": "decision error: <err.message>",
    "type": "invalid_request_error | rate_limit_error | server_error",
    "code": "optional"
  }
}
```

`type` = `invalid_request_error` when status 400, `rate_limit_error` when 429,
otherwise `server_error`. `code` only when `err.code` is `Some`.

### 11.3 Dashboard error envelope

All `/api/decisions/*` handlers (PATCH, test, try) use a different envelope —
no prefix, no `type`:

```json
{ "error": { "message": "<raw message>", "code": "optional" } }
```

with the handler's status (400/404/502/503/429 as applicable).

## 12. Dashboard and model-listing routes

### 12.1 View shape (`listDecisionModels` equivalent)

```json
{
  "id": 12,
  "platform": "cloudflare",
  "modelId": "@cf/cloudflare/clef",
  "displayName": "Cloudflare Clef",
  "priority": 3,
  "enabled": true,
  "quotaLabel": "",
  "contextWindow": 4096,
  "keyCount": 2,
  "healthyKeyCount": 1,
  "decisionsThisMonth": 7
}
```

- Source rows: `media_models` modality `decision`, ordered priority then id.
- `contextWindow`: `meta_json.contextWindow` when it is a number, else null.
- `keyCount` / `healthyKeyCount`: count `api_keys` rows **of the same platform**
  (all keys regardless of `enabled`; healthy = `enabled == 1 && status in
  ("healthy","unknown")`). Quirk kept as-is: custom rows also count every
  `custom` platform key, not just the bound `key_id`.
- `decisionsThisMonth`: `decision_month_counts_by_model` lookup keyed by
  `(platform, model_id)`, default 0.

### 12.2 `GET /api/decisions/models`

Return the JSON array of views (no wrapper). Empty catalog → `[]`.

### 12.3 `PATCH /api/decisions/models/:id`

- Path id parsed as `i64`; `id <= 0` → 400 `Invalid model id`.
- Body must contain boolean `enabled` → otherwise 400 `Provide enabled`.
- `repository::update_decision_model` returns false → 404 `Decision model not found`.
- Success → 200 with the updated row's full view (recompute counts; do not
  return zeros).

### 12.4 `POST /api/decisions/models/:id/test`

- `id <= 0` → 400 `Invalid model id`.
- Row must exist in the full list (disabled rows included) → otherwise 404
  `Decision model not found`.
- Request body (constant):

```json
{
  "state": "Ordered Tuesday, arrived Thursday. Packaging was clean and nothing was missing.",
  "questions": {
    "answer": {
      "type": "choice",
      "instructions": "Is this review positive or negative?",
      "criteria": { "positive": null, "negative": null }
    }
  }
}
```

- Run with `pin_row = Some(id)`, `model_pin = None`; measure latency around the
  whole call in the route.
- Success:

```json
{ "success": true, "model": "...", "provider": "...", "latencyMs": 123,
  "answer": "positive" }
```

  `answer` = `answers["answer"]["choice"]` when it is a string, else null.
- Failure: dashboard error envelope with the DecisionError status.

### 12.5 `POST /api/decisions/try`

Validation (`model` optional string min 1; `state` string 1..=20000;
`question` string 1..=2000; `options` array of 2..=20 strings each 1..=200
chars) — any failure → 400
`Provide text, a question and at least two options`.

Request to `run_decision`:

```json
{
  "state": "<state>",
  "questions": {
    "answer": {
      "type": "choice",
      "instructions": "<question>",
      "criteria": { "<option>": null, "...": null }
    }
  }
}
```

with `model_pin = model` (absent → automatic), `pin_row = None`.

Success: the full run result serialized directly:

```json
{
  "model": "...",
  "provider": "...",
  "answers": { ... },
  "usage": { "input_tokens": 0, "output_tokens": 0 },
  "modelVersion": "optional",
  "truncated": true
}
```

Note the camelCase `modelVersion` here (dashboard path); `/v1` maps it to
`model_version`.

Failure: dashboard error envelope.

### 12.6 `GET /v1/decisions/models`

```json
{
  "object": "list",
  "data": [
    {
      "id": "@cf/cloudflare/clef",
      "object": "decision_model",
      "provider": "cloudflare",
      "name": "Cloudflare Clef",
      "context_window": 4096,
      "available": true
    }
  ]
}
```

- Only `enabled` rows, priority order.
- `available` = `healthyKeyCount > 0` from the view above (not merely "a key is
  configured").
- `context_window` may be null.

## 13. Rust implementation gotchas

- Rewrite `server/src/routes/decisions.rs`; keep `router()`, repository calls,
  `DecisionRow::from_row`, `AdapterResult`, `Usage`, `DecisionError`,
  `RetryHintTracker`. Delete the `engines_for`/`block_in_place` leftover and
  the synthetic-row fallback: an empty catalog is a valid state (empty list,
  503 `no_decision_keys` on inference).
- `serde_json::Map` is BTreeMap-backed here (no `preserve_order` feature).
  Never rely on object key order for correctness:
  - parse questions/fields into `Vec<(String, ...)>` for iteration order
    (custom per-question calls, blockrun/order-sensitive output);
  - criteria objects can be iterated in sorted order (only tanod tie-breaks and
    option listing are affected; acceptable).
- The repository returns candidate keys already in random order; take the first
  eligible candidate rather than re-shuffling.
- Do not import `tracing::error` while defining a local `fn error(...)`;
  `error()` name collision. Only import what is used to keep clippy clean.
- Exact user-visible strings matter, including Unicode: `→` in the two pinned
  model messages, en dashes in `2–10`, `0–{n}`, and the apostrophes.
- Length limits use character counts (`chars().count()`), not bytes.
- No `regex` crate: implement the prose retry parser with a hand-written
  scanner as specified in §9.
- HTTP-date parsing: `chrono::DateTime::parse_from_rfc2822`, then
  `parse_from_rfc3339`; unparseable → None.
- Build one `reqwest::Client` per `run_decision` call:
  `Client::builder().timeout(Duration::from_millis(30_000)).redirect(RedirectPolicy::none())`.
  Pass `&Client` into adapters; do not build per request.
- Capture the `retry-after` header before consuming an error body; reqwest
  `Response` headers are available before `.text()`.
- `json!` macro has no object-spread syntax; build conditional fields with
  `as_object_mut().insert(...)`.
- All logging/settlement calls are best-effort: ignore their errors, never fail
  the decision because of them.
- Keep `get_decision_model` unused if not needed; avoid dead-code warnings with
  `#[allow(dead_code)]` only if necessary.
- No auth middleware on these routes; no client-abort handling (499) in this
  project; no Cloudflare neuron metering; no budget alerts; no `client_agent`
  column in the logging helper.
- Wire-up in `server/src/routes.rs`: `pub mod decisions;` and merge
  `decisions::router()`; verify no path conflicts with existing routes.

## 14. Tests to add (`server/src/lib.rs` tests module)

Use the existing in-memory DB harness and `axum-test` patterns. Seed rows with:

```rust
repository::insert_media_model(
    pool, "cloudflare", "@cf/cloudflare/clef", "Cloudflare Clef",
    "decision", true, "", None, Some(r#"{"contextWindow":4096}"#), "test",
).await
```

Cases:

1. Empty catalog: `GET /api/decisions/models` → `[]`;
   `GET /v1/decisions/models` → `{"object":"list","data":[]}`.
2. Seeded rows (two platforms): dashboard views contain the exact fields,
   `keyCount`/`healthyKeyCount` 0, `decisionsThisMonth` 0,
   `contextWindow` 4096; `/v1` list has both, `available` false,
   `context_window` 4096.
3. PATCH: `{"enabled": false}` → 200 with `enabled:false`;
   `{"enabled":"x"}` → 400 `Provide enabled`; unknown id → 404
   `Decision model not found`; id 0 → 400 `Invalid model id`;
   `/v1/decisions/models` excludes disabled rows afterwards.
4. `/api/decisions/try` with `{}` → 400
   `Provide text, a question and at least two options`; one option → 400;
   valid body with no keys → 503 dashboard envelope message
   `No decision model is available. Add a Cloudflare or OpenRouter key on the Keys page.`
5. `/v1/decisions` with `{"state":"x"}` → 400
   `Send either questions or fields`; with both questions and fields → same;
   fields with non-string state → 400 `Extraction requires text state`;
   `state: ""` → 400 `Invalid request: ...state is required...`.
6. Unknown pinned model → 400
   `Unknown decision model 'nope'. Use 'auto' or a model id from GET /v1/decisions/models.`
7. Clairic pinned with questions → 400
   `Clairic requires fields, not questions`.
8. Valid request, no keys → 503 body:
   `{"error":{"message":"decision error: No decision model is available. Add a Cloudflare or OpenRouter key on the Keys page.","type":"server_error","code":"no_decision_keys"}}`.
9. `/v1/systemone` behaves identically (same 503).
10. Validation-detail format: a bad question type produces
    `Invalid request: questions.<id>.type: ...` with
    `type: "invalid_request_error"`.

## 15. Smoke checklist (running server)

1. `cargo fmt --all`
2. `cargo clippy --workspace --all-targets` (no new warnings)
3. `cargo test --workspace` (baseline 53 + new tests green)
4. `cargo build --release`; `pkill -x exollmai`; restart:
   `setsid -f ~/.local/bin/exollmai serve --port 8080 > /tmp/opencode/exollmai.log 2>&1 < /dev/null`
5. `curl -s localhost:8080/api/decisions/models` → `[]` (or seeded views)
6. `curl -s localhost:8080/v1/decisions/models` → `{"object":"list","data":[]}`
7. `curl -s -X POST localhost:8080/v1/decisions -H 'content-type: application/json' -d '{"state":"x","questions":{"a":{"type":"choice","instructions":"Is it good?","criteria":{"yes":null,"no":null}}}}'`
   → 503 `no_decision_keys` envelope
8. `curl -s -X POST localhost:8080/v1/decisions -H 'content-type: application/json' -d '{"state":"x","questions":{"a":{"type":"choice","instructions":"i"}},"fields":{"f":{"type":"text"}}}'`
   → 400 `Send either questions or fields`
9. `curl -s -X POST localhost:8080/api/decisions/try -H 'content-type: application/json' -d '{}'`
   → 400 `Provide text, a question and at least two options`
10. Tail `/tmp/opencode/exollmai.log` for panics or route conflicts.

## 16. Definition of done

- `decisions.rs` implements §5–§12 with no unused/ambiguous imports and no
  synthetic catalog fallback.
- All seven routes merged and reachable; dashboard and `/v1` envelopes match
  §11–§12 exactly (including camelCase `modelVersion` on `/try` and
  snake_case `model_version` on `/v1`).
- Adapter error strings, cooldown mapping, budget gate, retry-hint aggregation,
  and final error mapping match §6–§10 exactly.
- New tests from §14 pass; workspace clippy/fmt clean; smoke checklist passes.

