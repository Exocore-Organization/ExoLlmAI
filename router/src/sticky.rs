use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::{debug, trace};

pub struct StickySessionManager {
    sessions: Arc<RwLock<HashMap<String, StickySession>>>,
    ttl: Duration,
    max_sessions: usize,
}

#[derive(Debug, Clone)]
pub struct StickySession {
    pub session_id: String,
    pub model_id: String,
    pub created_at: Instant,
    pub last_used: Instant,
    pub request_count: u64,
}

impl StickySessionManager {
    pub fn new(ttl: Duration, max_sessions: usize) -> Self {
        let manager = Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            ttl,
            max_sessions,
        };
        manager.start_cleanup_task();
        manager
    }

    fn start_cleanup_task(&self) {
        let sessions = self.sessions.clone();
        let ttl = self.ttl;
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            loop {
                interval.tick().await;
                let now = Instant::now();
                sessions
                    .write()
                    .await
                    .retain(|_, session| now.duration_since(session.last_used) < ttl);
            }
        });
    }

    pub async fn get_model(&self, session_id: &str) -> Option<String> {
        let mut sessions = self.sessions.write().await;
        if let Some(session) = sessions.get_mut(session_id) {
            if session.last_used.elapsed() < self.ttl {
                session.last_used = Instant::now();
                session.request_count += 1;
                trace!("Sticky session {} -> {}", session_id, session.model_id);
                return Some(session.model_id.clone());
            } else {
                sessions.remove(session_id);
            }
        }
        None
    }

    pub async fn set_model(&self, session_id: &str, model_id: &str) {
        let mut sessions = self.sessions.write().await;

        if sessions.len() >= self.max_sessions && !sessions.contains_key(session_id) {
            if let Some(oldest) = sessions
                .iter()
                .min_by_key(|(_, s)| s.last_used)
                .map(|(k, _)| k.clone())
            {
                sessions.remove(&oldest);
            }
        }

        sessions.insert(
            session_id.to_string(),
            StickySession {
                session_id: session_id.to_string(),
                model_id: model_id.to_string(),
                created_at: Instant::now(),
                last_used: Instant::now(),
                request_count: 1,
            },
        );

        debug!("Set sticky session {} -> {}", session_id, model_id);
    }

    pub async fn remove(&self, session_id: &str) -> bool {
        self.sessions.write().await.remove(session_id).is_some()
    }

    pub async fn clear_expired(&self) -> usize {
        let now = Instant::now();
        let mut sessions = self.sessions.write().await;
        let initial_len = sessions.len();
        sessions.retain(|_, session| now.duration_since(session.last_used) < self.ttl);
        initial_len - sessions.len()
    }

    pub async fn stats(&self) -> StickyStats {
        let sessions = self.sessions.read().await;
        StickyStats {
            total_sessions: sessions.len(),
            active_sessions: sessions
                .values()
                .filter(|s| s.last_used.elapsed() < self.ttl)
                .count(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StickyStats {
    pub total_sessions: usize,
    pub active_sessions: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_sticky_session() {
        let manager = StickySessionManager::new(Duration::from_secs(60), 1000);

        manager.set_model("session-1", "model-a").await;
        assert_eq!(manager.get_model("session-1").await, Some("model-a".into()));

        manager.set_model("session-1", "model-b").await;
        assert_eq!(manager.get_model("session-1").await, Some("model-b".into()));

        assert!(manager.remove("session-1").await);
        assert_eq!(manager.get_model("session-1").await, None);
    }

    #[tokio::test]
    async fn test_sticky_expiry() {
        let manager = StickySessionManager::new(Duration::from_millis(50), 1000);

        manager.set_model("session-1", "model-a").await;
        assert_eq!(manager.get_model("session-1").await, Some("model-a".into()));

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(manager.get_model("session-1").await, None);
    }
}
