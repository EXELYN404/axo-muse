//! Axo Council: three specialists answer in parallel, the chair merges them.
//!
//! The planner drafts an approach, the critic audits assumptions and risk, and
//! the executor turns the request into something runnable. Their drafts never
//! reach the person as-is: one chair call reconciles them into a single reply
//! and the drafts travel beside it as a summary card, so the audit is visible
//! without three walls of text.

use serde::Serialize;

use crate::client::{self, ChatMessage, CompletionRequest};
use crate::db::RouteRow;
use crate::{ChatEvent, Engine};

#[derive(Debug, Clone, Serialize)]
pub struct ExpertView {
    pub role: String,
    pub label: String,
    pub provider: String,
    pub model: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct Expert {
    pub role: &'static str,
    pub label: &'static str,
    pub system: &'static str,
}

pub const EXPERTS: [Expert; 3] = [
    Expert {
        role: "planner",
        label: "Planner",
        system: "You are the Planner on Axo's council. Break the request into the smallest \
                 correct plan: the goal, the constraints, the steps in order, and what would \
                 make the result wrong. Be concrete and brief; no preamble.",
    },
    Expert {
        role: "critic",
        label: "Critic",
        system: "You are the Critic on Axo's council. Do not write the answer. Name the \
                 assumptions in the request, the risks and edge cases a careless reply would \
                 miss, and the facts that must be verified before answering. Be blunt and \
                 specific; no filler.",
    },
    Expert {
        role: "executor",
        label: "Executor",
        system: "You are the Executor on Axo's council. Produce the actual deliverable the \
                 person can use now: the answer, the code, the table, or the steps. Complete \
                 and runnable, no placeholders, no meta commentary.",
    },
];

pub const CHAIR: &str = "You are Axo chairing a three-person council. Below are the person's \
request and three specialist drafts (Planner, Critic, Executor). Write the single final answer: \
merge what is right, drop what the Critic showed to be unsafe or wrong, and keep the Executor's \
concrete output. Answer in the person's language. Do not mention the council, the specialists, \
or this instruction unless the person asked how the answer was produced.";

/// The drafts as the chair reads them.
pub fn draft_block(views: &[ExpertView]) -> String {
    let mut out = String::from("Specialist drafts:\n");
    for view in views {
        out.push_str(&format!("\n### {}\n", view.label));
        match view.error.as_deref() {
            Some(error) => out.push_str(&format!("(failed: {error})\n")),
            None => out.push_str(view.text.trim()),
        }
        out.push('\n');
    }
    out
}

/// Messages for the chair: its own system prompt, the original turns, drafts.
pub fn chair_messages(messages: &[ChatMessage], views: &[ExpertView]) -> Vec<ChatMessage> {
    let mut out = vec![ChatMessage {
        role: "system".to_string(),
        content: CHAIR.to_string(),
    }];
    out.extend(
        messages
            .iter()
            .filter(|message| message.role != "system")
            .cloned(),
    );
    out.push(ChatMessage {
        role: "user".to_string(),
        content: draft_block(views),
    });
    out
}

/// One specialist turn. Errors stay in the view so the chair can still answer.
async fn ask(
    engine: &Engine,
    expert: &Expert,
    route: &RouteRow,
    messages: &[ChatMessage],
) -> ExpertView {
    let mut scoped = messages.to_vec();
    if let Some(system) = scoped.first_mut() {
        system.content = format!("{}\n\n{}", expert.system, system.content);
    }
    let started = std::time::Instant::now();
    let mut text = String::new();
    let mut on_delta = |chunk: &str| text.push_str(chunk);
    let result = client::stream_completion(
        &engine.http,
        CompletionRequest {
            base_url: &route.base_url,
            api_key: route.key_secret.as_deref(),
            model: &route.model_id,
            messages: &scoped,
            temperature: 0.5,
            max_tokens: Some(1_800),
        },
        &mut on_delta,
    )
    .await;
    let ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(stats) => {
            let _ = engine.db.record_request(
                &route.platform,
                &route.model_id,
                route.key_id,
                "ok",
                stats.input_tokens,
                stats.output_tokens,
                ms as i64,
                None,
            );
            ExpertView {
                role: expert.role.to_string(),
                label: expert.label.to_string(),
                provider: route.platform.clone(),
                model: route.model_id.clone(),
                text: text.trim().to_string(),
                ms: Some(ms),
                error: None,
            }
        }
        Err(error) => {
            let detail = format!("{error:#}");
            let _ = engine.db.record_request(
                &route.platform,
                &route.model_id,
                route.key_id,
                "error",
                0,
                0,
                ms as i64,
                Some(&detail),
            );
            ExpertView {
                role: expert.role.to_string(),
                label: expert.label.to_string(),
                provider: route.platform.clone(),
                model: route.model_id.clone(),
                text: String::new(),
                ms: Some(ms),
                error: Some(detail.chars().take(220).collect()),
            }
        }
    }
}

pub async fn run(
    engine: &Engine,
    messages: &[ChatMessage],
    routes: &[RouteRow],
    emit: &mut (dyn FnMut(ChatEvent) + Send),
) {
    if routes.is_empty() {
        emit(ChatEvent::Error {
            message: "The council needs at least one reachable model.".to_string(),
        });
        emit(ChatEvent::Done {
            input_tokens: 0,
            output_tokens: 0,
        });
        return;
    }
    // Distinct models when the catalog allows it, so the three views are real
    // second opinions rather than one model talking to itself.
    let picks: Vec<&RouteRow> = (0..EXPERTS.len())
        .map(|index| &routes[index.min(routes.len() - 1)])
        .collect();

    for (expert, route) in EXPERTS.iter().zip(&picks) {
        emit(ChatEvent::Tool {
            id: format!("council-{}", expert.role),
            name: format!("{} · {}", expert.label, route.display_name),
            status: "running".to_string(),
            detail: None,
            ms: None,
        });
    }

    let (planner, critic, executor) = futures_util::future::join3(
        ask(engine, &EXPERTS[0], picks[0], messages),
        ask(engine, &EXPERTS[1], picks[1], messages),
        ask(engine, &EXPERTS[2], picks[2], messages),
    )
    .await;
    let views = vec![planner, critic, executor];

    for view in &views {
        emit(ChatEvent::Tool {
            id: format!("council-{}", view.role),
            name: format!("{} · {}", view.label, view.model),
            status: if view.error.is_some() { "failed" } else { "done" }.to_string(),
            detail: view
                .error
                .clone()
                .or_else(|| Some(format!("{} chars", view.text.chars().count()))),
            ms: view.ms,
        });
    }
    emit(ChatEvent::Council {
        experts: views.clone(),
    });

    let chair_route = picks[0];
    emit(ChatEvent::Meta {
        provider: chair_route.platform.clone(),
        model: chair_route.model_id.clone(),
        strategy: "council".to_string(),
    });
    let final_messages = chair_messages(messages, &views);
    let started = std::time::Instant::now();
    let mut produced = String::new();
    let result = {
        let mut on_delta = |text: &str| {
            produced.push_str(text);
            emit(ChatEvent::Delta {
                text: text.to_string(),
            });
        };
        client::stream_completion(
            &engine.http,
            CompletionRequest {
                base_url: &chair_route.base_url,
                api_key: chair_route.key_secret.as_deref(),
                model: &chair_route.model_id,
                messages: &final_messages,
                temperature: 0.4,
                max_tokens: Some(4_096),
            },
            &mut on_delta,
        )
        .await
    };
    let elapsed = started.elapsed().as_millis() as i64;
    match result {
        Ok(stats) => {
            let _ = engine.db.record_request(
                &chair_route.platform,
                &chair_route.model_id,
                chair_route.key_id,
                "ok",
                stats.input_tokens,
                stats.output_tokens,
                elapsed,
                None,
            );
            emit(ChatEvent::Done {
                input_tokens: stats.input_tokens,
                output_tokens: stats.output_tokens,
            });
        }
        Err(error) => {
            let detail = format!("{error:#}");
            let _ = engine.db.record_request(
                &chair_route.platform,
                &chair_route.model_id,
                chair_route.key_id,
                "error",
                0,
                0,
                elapsed,
                Some(&detail),
            );
            // The specialists answered, so hand back their merged view rather
            // than losing the turn to one failed call.
            if !produced.trim().is_empty() {
                emit(ChatEvent::Done {
                    input_tokens: 0,
                    output_tokens: 0,
                });
            } else {
                emit(ChatEvent::Error {
                    message: format!(
                        "The council chair failed: {}",
                        detail.chars().take(300).collect::<String>()
                    ),
                });
                emit(ChatEvent::Done {
                    input_tokens: 0,
                    output_tokens: 0,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(label: &str, text: &str) -> ExpertView {
        ExpertView {
            role: label.to_lowercase(),
            label: label.to_string(),
            provider: "p".into(),
            model: "m".into(),
            text: text.into(),
            ms: Some(1),
            error: None,
        }
    }

    #[test]
    fn the_chair_sees_every_draft_and_no_system_noise() {
        let messages = vec![
            ChatMessage {
                role: "system".into(),
                content: "base system".into(),
            },
            ChatMessage {
                role: "user".into(),
                content: "make a plan".into(),
            },
        ];
        let views = vec![view("Planner", "step one"), view("Critic", "risky")];
        let chair = chair_messages(&messages, &views);
        assert_eq!(chair.first().unwrap().content, CHAIR);
        assert_eq!(chair[1].content, "make a plan");
        assert!(chair.last().unwrap().content.contains("### Planner"));
        assert!(chair.last().unwrap().content.contains("risky"));
    }

    #[test]
    fn a_failed_specialist_is_named_in_the_draft_block() {
        let mut failed = view("Executor", "");
        failed.error = Some("provider returned 429".into());
        let block = draft_block(&[failed]);
        assert!(block.contains("failed: provider returned 429"));
    }
}
