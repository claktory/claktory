//! claktory:org/org, for an app that holds a role in its organization:
//! each function is asked of factoryd (OrgAsk) with the token of whoever
//! drives the call it's made in, and factoryd checks it and answers. The
//! host decides nothing here: it only carries the question and the answer.

use factory_protocol::apps::{
    OrgAnswer, OrgAsk, OrgDecideDevice, OrgDeploy, OrgDeployRole, OrgDeployState, OrgDoorPhase, OrgErrorKind, OrgNothing, OrgPublish,
    OrgRead, frame::Body, org_answer::Answer, org_ask::Ask,
};

use crate::app::State;
use crate::app::organized::claktory::org::org::{
    Agent, Belonging, DeployRole, DeployState, Deploying, Document, DoorOpen, DoorState, Host, OrgError, PulledClaktory, PulledList, Role,
    WaitingDevice,
};

impl State {
    /// factoryd's answer to `ask`, made in the call running now.
    fn org(&self, ask: Ask) -> impl Future<Output = Result<Answer, OrgError>> + Send + 'static {
        let asked = Body::OrgAsk(OrgAsk { app_id: self.app_id.clone(), driven: self.driven, ask: Some(ask) });
        let outbox = self.outbox.clone();
        async move {
            match outbox.ask(asked).await {
                Some(Body::OrgAnswer(OrgAnswer { answer: Some(Answer::Error(error)) })) => Err(match error.kind() {
                    OrgErrorKind::NotGranted => OrgError::NotGranted(error.text),
                    OrgErrorKind::NoDriver => OrgError::NoDriver,
                    OrgErrorKind::NotHere => OrgError::NotHere,
                    OrgErrorKind::Locked => OrgError::Locked,
                    OrgErrorKind::Invalid => OrgError::Invalid(error.text),
                    OrgErrorKind::Stale => OrgError::Stale(error.stale),
                    OrgErrorKind::Failed => OrgError::Failed(error.text),
                }),
                Some(Body::OrgAnswer(OrgAnswer { answer: Some(answer) })) => Ok(answer),
                _ => Err(unreadable()),
            }
        }
    }
}

fn unreadable() -> OrgError {
    OrgError::Failed("Claktory didn't answer.".to_owned())
}

fn nothing() -> OrgNothing {
    OrgNothing {}
}

impl Host for State {
    async fn membership(&mut self) -> wasmtime::Result<Option<Belonging>> {
        Ok(match self.org(Ask::Membership(nothing())).await {
            Ok(Answer::Belonging(belonging)) => {
                let role = match belonging.role.as_str() {
                    "org" => Role::Org,
                    "member" => Role::Member,
                    _ => return Ok(None),
                };
                Some(Belonging { org: belonging.org, role, here: belonging.here })
            }
            _ => None,
        })
    }

    async fn driver(&mut self) -> wasmtime::Result<Option<String>> {
        Ok(match self.org(Ask::Driver(nothing())).await {
            Ok(Answer::Driver(driver)) => Some(driver),
            _ => None,
        })
    }

    async fn may(&mut self, permission: String) -> wasmtime::Result<bool> {
        Ok(matches!(self.org(Ask::May(permission)).await, Ok(Answer::May(true))))
    }

    async fn read(&mut self, topic: String, scope: String) -> wasmtime::Result<Result<Option<Document>, OrgError>> {
        Ok(match self.org(Ask::Read(OrgRead { topic, scope })).await {
            Ok(Answer::Document(document)) => Ok(Some(Document { version: document.version, body: document.body })),
            Ok(Answer::None(_)) => Ok(None),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn publish(&mut self, topic: String, scope: String, body: String, after: u64) -> wasmtime::Result<Result<u64, OrgError>> {
        Ok(match self.org(Ask::Publish(OrgPublish { topic, scope, body, after })).await {
            Ok(Answer::Published(version)) => Ok(version),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn waiting(&mut self) -> wasmtime::Result<Result<Vec<WaitingDevice>, OrgError>> {
        Ok(match self.org(Ask::Waiting(nothing())).await {
            Ok(Answer::Waiting(list)) => Ok(list
                .devices
                .into_iter()
                .map(|device| WaitingDevice {
                    id: device.id,
                    email: device.email,
                    name: device.name,
                    platform: device.platform,
                    asked: device.asked,
                    another_account: device.another_account,
                })
                .collect()),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn decide_device(&mut self, id: String, approve: bool) -> wasmtime::Result<Result<(), OrgError>> {
        Ok(match self.org(Ask::DecideDevice(OrgDecideDevice { id, approve })).await {
            Ok(Answer::Decided(_)) => Ok(()),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn agents(&mut self) -> wasmtime::Result<Result<Vec<Agent>, OrgError>> {
        Ok(match self.org(Ask::Agents(nothing())).await {
            Ok(Answer::Agents(list)) => {
                Ok(list.agents.into_iter().map(|agent| Agent { id: agent.id, name: agent.name, principal: agent.principal }).collect())
            }
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn door(&mut self) -> wasmtime::Result<Result<DoorState, OrgError>> {
        Ok(match self.org(Ask::Door(nothing())).await {
            Ok(Answer::Door(door)) => Ok(match door.phase() {
                OrgDoorPhase::None => DoorState::None,
                OrgDoorPhase::Claiming => DoorState::Claiming,
                OrgDoorPhase::Open => DoorState::Open(DoorOpen {
                    accepted: door.accepted,
                    notices: door.notices,
                    at: (door.at != 0).then_some(door.at),
                }),
                OrgDoorPhase::Claimed => DoorState::Claimed(door.at),
            }),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn set_door_grant(&mut self, grant: String) -> wasmtime::Result<Result<(), OrgError>> {
        Ok(match self.org(Ask::SetDoorGrant(grant)).await {
            Ok(Answer::DoorSet(_)) => Ok(()),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn pulled(&mut self, topic: String, scope: String) -> wasmtime::Result<Result<Option<PulledList>, OrgError>> {
        Ok(match self.org(Ask::Pulled(OrgRead { topic, scope })).await {
            Ok(Answer::Pulled(list)) => Ok(Some(PulledList {
                current: list.current,
                signed_at: list.signed_at,
                every: list.every,
                claktories: list
                    .claktories
                    .into_iter()
                    .map(|pulled| PulledClaktory {
                        claktory: pulled.claktory,
                        holds: pulled.holds,
                        seen_at: (pulled.seen_at != 0).then_some(pulled.seen_at),
                        behind: pulled.behind,
                    })
                    .collect(),
            })),
            Ok(Answer::None(_)) => Ok(None),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn deploy(&mut self, name: String, size: String, host: String, role: DeployRole) -> wasmtime::Result<Result<String, OrgError>> {
        let role = match role {
            DeployRole::Member => OrgDeployRole::Member,
            DeployRole::Chat => OrgDeployRole::Chat,
        };
        Ok(match self.org(Ask::Deploy(OrgDeploy { name, size, host, role: role.into() })).await {
            Ok(Answer::Deploying(id)) => Ok(id),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn deploys(&mut self) -> wasmtime::Result<Result<Vec<Deploying>, OrgError>> {
        Ok(match self.org(Ask::Deploys(nothing())).await {
            Ok(Answer::Deploys(list)) => Ok(list
                .deploys
                .into_iter()
                .map(|deploying| Deploying {
                    role: match deploying.role() {
                        OrgDeployRole::Member => DeployRole::Member,
                        OrgDeployRole::Chat => DeployRole::Chat,
                    },
                    state: match deploying.state() {
                        OrgDeployState::Asking => DeployState::Asking,
                        OrgDeployState::Started => DeployState::Started,
                        OrgDeployState::Joined => DeployState::Joined,
                        OrgDeployState::Failed => DeployState::Failed,
                    },
                    id: deploying.id,
                    name: deploying.name,
                    host: deploying.host,
                    why: deploying.why,
                    at: deploying.at,
                })
                .collect()),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }

    async fn release(&mut self) -> wasmtime::Result<Result<Option<String>, OrgError>> {
        Ok(match self.org(Ask::Release(nothing())).await {
            Ok(Answer::Release(release)) => Ok(Some(release)),
            Ok(Answer::None(_)) => Ok(None),
            Ok(_) => Err(unreadable()),
            Err(error) => Err(error),
        })
    }
}
