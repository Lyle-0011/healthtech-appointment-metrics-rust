use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{env, time::Duration};

const BASE_URL: &str = "https://api.infrai.cc";
// Canonical metric boundary: metrics.report.

#[derive(Debug)]
enum ServiceError {
    MissingKey,
    Transport(reqwest::Error),
    Decode(serde_json::Error),
    Api { status: u16, code: String, detail: String },
    RetryExhausted,
    InvalidAppointment(String),
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingKey => write!(f, "INFRAI_API_KEY is required"),
            Self::Transport(e) => write!(f, "transport error: {e}"),
            Self::Decode(e) => write!(f, "response decode error: {e}"),
            Self::Api { status, code, detail } => write!(f, "Infrai rejected request ({status}): {code} {detail}"),
            Self::RetryExhausted => write!(f, "retry budget exhausted"),
            Self::InvalidAppointment(message) => write!(f, "invalid appointment: {message}"),
        }
    }
}

impl std::error::Error for ServiceError {}

#[derive(Debug, Clone, Serialize)]
struct Appointment {
    id: String,
    patient_id: String,
    starts_in_minutes: i32,
    confirmed: bool,
}

#[derive(Debug, PartialEq)]
enum NotificationDecision {
    SendReminder,
    HoldForConfirmation,
}

fn notification_decision(appointment: &Appointment) -> Result<NotificationDecision, ServiceError> {
    if appointment.patient_id.trim().is_empty() {
        return Err(ServiceError::InvalidAppointment("patient id is empty".into()));
    }
    if appointment.starts_in_minutes < 0 {
        return Err(ServiceError::InvalidAppointment("appointment is in the past".into()));
    }
    if appointment.confirmed && appointment.starts_in_minutes <= 60 {
        Ok(NotificationDecision::SendReminder)
    } else {
        Ok(NotificationDecision::HoldForConfirmation)
    }
}

#[derive(Debug, Deserialize)]
struct Envelope {
    ok: bool,
    data: Option<Value>,
    error: Option<ApiErrorBody>,
}

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    code: Option<String>,
    message: Option<String>,
    hint: Option<String>,
}

struct InfraiClient {
    http: Client,
    key: String,
}

impl InfraiClient {
    fn from_env() -> Result<Self, ServiceError> {
        let key = env::var("INFRAI_API_KEY").map_err(|_| ServiceError::MissingKey)?;
        Ok(Self { http: Client::new(), key })
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, ServiceError> {
        for attempt in 0..3u32 {
            let mut request = self.http.request(method.clone(), format!("{BASE_URL}{path}"))
                .header("Authorization", format!("Bearer {}", self.key))
                .header("Accept", "application/json");
            if let Some(payload) = body.clone() {
                request = request.json(&payload);
            }
            let response = request.send().await.map_err(ServiceError::Transport)?;
            let status = response.status();
            let retry_after = response.headers().get("Retry-After").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
            let raw = response.text().await.map_err(ServiceError::Transport)?;
            let envelope: Envelope = serde_json::from_str(&raw).map_err(ServiceError::Decode)?;

            if !envelope.ok {
                let error = envelope.error.unwrap_or(ApiErrorBody { code: None, message: None, hint: None });
                let detail = error.message.or(error.hint).unwrap_or_else(|| "request rejected".into());
                return Err(ServiceError::Api { status: status.as_u16(), code: error.code.unwrap_or_else(|| "API_REJECTED".into()), detail });
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let wait = retry_after.unwrap_or(2u64.saturating_pow(attempt + 1));
                tokio::time::sleep(Duration::from_secs(wait)).await;
                continue;
            }
            if status.is_server_error() {
                tokio::time::sleep(Duration::from_secs(2u64.saturating_pow(attempt + 1))).await;
                continue;
            }
            return Ok(envelope.data.unwrap_or(Value::Null));
        }
        Err(ServiceError::RetryExhausted)
    }

    async fn report_metric(&self, kind: &str, name: &str, value: f64, request_id: &str) -> Result<Value, ServiceError> {
        self.call(Method::POST, "/v1/metrics/report", Some(json!({
            "type": kind, "name": name, "value": value, "idempotency_key": request_id
        }))).await
    }

    async fn usage_timeseries(&self) -> Result<Value, ServiceError> {
        self.call(Method::GET, "/v1/account/usage/timeseries", None).await
    }
}

#[derive(Debug)]
struct WorkflowResult {
    decision: NotificationDecision,
    metric_ids: Vec<String>,
}

async fn process_appointment(client: &InfraiClient, appointment: &Appointment) -> Result<WorkflowResult, ServiceError> {
    let decision = notification_decision(appointment)?;
    let outcome = match decision {
        NotificationDecision::SendReminder => "sent",
        NotificationDecision::HoldForConfirmation => "held",
    };
    let metric = client.report_metric("counter", &format!("appointments.notification.{outcome}"), 1.0, &format!("appointment-{}-{outcome}", appointment.id)).await?;
    let _spend_chart = client.usage_timeseries().await?;
    let metric_id = metric.get("metric_id").and_then(Value::as_str).unwrap_or("accepted").to_string();
    Ok(WorkflowResult { decision, metric_ids: vec![metric_id] })
}

#[tokio::main]
async fn main() -> Result<(), ServiceError> {
    let appointment = Appointment { id: "apt-1007".into(), patient_id: "patient-84".into(), starts_in_minutes: 30, confirmed: true };
    let client = InfraiClient::from_env()?;
    let result = process_appointment(&client, &appointment).await?;
    println!("appointment={} decision={:?} metric_ids={:?}", appointment.id, result.decision, result.metric_ids);
    println!("business metrics and platform usage use one Infrai key and base URL");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_appointment_within_one_hour_sends_a_safe_reminder() {
        let appointment = Appointment { id: "apt-test".into(), patient_id: "patient-test".into(), starts_in_minutes: 45, confirmed: true };
        assert_eq!(notification_decision(&appointment).unwrap(), NotificationDecision::SendReminder);
    }
}
