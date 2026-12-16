use anyhow::{Context, Result};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    agent::{Agent, Turn},
    context::{Invocation, Part},
    prompts,
    session::{Call, Message},
    tools,
};

pub fn explicit_call(invocation: Invocation) -> Call {
    Call {
        id: format!("call_{}", Uuid::new_v4().simple()),
        name: super::NAME.to_owned(),
        arguments: json!({"name":invocation.name,"arguments":invocation.args}),
    }
}

pub async fn run(agent: &Agent, args: &Value, source: tools::Source) -> Result<String> {
    let name = tools::string(args, "name")?;
    let skill = agent
        .env
        .instructions
        .skills
        .get(name)
        .filter(|s| match source {
            tools::Source::User => s.visible,
            tools::Source::Model => s.automatic,
        })
        .context("Skill is missing or unavailable for this invocation")?;
    let args = args["arguments"].as_str().unwrap_or("");
    let (parts, used_args) = skill.render(args, agent.env.id)?;
    let mut body = String::new();
    for part in parts {
        match part {
            Part::Text(text) => body.push_str(&text),
            Part::Command(command) => {
                agent.activity(&format!("{name} · {command}"));
                body.push_str(
                    &tools::dispatch(agent, tools::Request::SkillCommand(&command)).await?,
                );
            }
        }
    }
    let content = prompts::skill(skill, &body, if used_args { "" } else { args });
    if skill.fork && !agent.is_worker() {
        let worker = agent.worker(1);
        worker.record(Message::User(content))?;
        match worker.run().await? {
            Turn::Answer(answer) => Ok(answer),
            Turn::Declined => Ok(String::new()),
        }
    } else {
        Ok(content)
    }
}
