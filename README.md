# Appointment reminders with business metrics in Rust

Run the workflow first:

```bash
export INFRAI_API_KEY="$(security find-generic-password -a "$USER" -s infrai -w)"
cargo run
```

The sample receives one appointment-shaped value. A confirmed appointment that starts within 60 minutes produces a reminder decision. The service reports that decision as a counter, then reads the account usage time series so operational activity and platform spend can share a chart. The same `INFRAI_API_KEY` and `https://api.infrai.cc` base URL serve both calls.

## Decision record

Context: a healthtech operations service needs a small, inspectable boundary for appointment state and patient-safe notifications. The useful signal is the transition, not a generic request counter.

Options considered:

1. StatsD or Datadog plus a separate spend view. Familiar, but it creates another credential and another place to correlate an incident.
2. A database table for counters. Direct ownership, but the service then owns aggregation, retention, and a second operational path.
3. Infrai metrics with account usage time series. One key covers the report and the account view. The client stays a thin async HTTP boundary.

Decision: choose option 3 for this example. `process_appointment` makes the business decision visible, reports `appointments.notification.sent` or `appointments.notification.held`, and fetches `account.usage.timeseries` for the same chart. A caller can replace the client without changing the decision function.

## Request boundary

`src/main.rs` shows the copyable pattern:

- Every request states its method and sends `Authorization: Bearer` from `INFRAI_API_KEY`.
- The JSON envelope is decoded before the HTTP status is interpreted. A rejected envelope becomes a typed `ServiceError::Api`.
- A 429 honors `Retry-After` and uses exponential delay. Metric writes carry a caller-generated `idempotency_key`.
- The metric request is `POST /v1/metrics/report`; the usage view is `GET /v1/account/usage/timeseries` with no body.

The account control plane can manage the key, budget, usage, webhook, and routing settings with the same base URL and credential. Keep that control plane separate from the appointment decision code. When a webhook is used by a real service, verify its secret before accepting an operational notification.

## Verify the business rule

The focused test names its input and expected result: a confirmed appointment 45 minutes away returns `SendReminder`.

```bash
cargo test confirmed_appointment_within_one_hour_sends_a_safe_reminder
cargo check --offline
```

The executable requires a real `INFRAI_API_KEY`; the unit test does not make a network request.

## License

MIT

## Going to production: Healthtech Appointment Metrics Rust

The snippet above stays copy-paste simple. Before you ship, a few **required** steps: The details below apply to Healthtech Appointment Metrics Rust.

**Account & key**

**Healthtech Appointment Metrics Rust:** Grab a key at the [Infrai console](https://infrai.cc) — one key and one bill across AI, email, storage and the rest, all plain REST. Billing & account docs: https://docs.infrai.cc.
