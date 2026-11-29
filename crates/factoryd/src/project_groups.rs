//! Project groups: projects gathered under a named row in the sidebar,
//! which folds away the same on every device. Arrangement only: a project
//! in a group works exactly as one outside any, and messaging, leads,
//! pipes, folders and archiving stay per project. Kept in config.json
//! (`project_groups`, in the person's order, each listing its projects), so
//! every device shows the same groups; whether one is folded is kept with
//! the projects' folds in factory.db. The person arranges them from the
//! app; an admin agent such as Rivet, with projects_group
//! (`crate::extensions::settings`).

use factory_protocol::v1;

use crate::config::{Config, ProjectGroupConfig};
use crate::factory::{Factory, Inner, RequestError};

/// The longest a group's name gets, in characters.
const NAME_CHARS: usize = 80;

/// Workspace.project_groups, in order.
pub(crate) fn view(inner: &Inner) -> Vec<v1::ProjectGroup> {
    inner
        .config
        .project_groups
        .iter()
        .zip(0u32..)
        .map(|(group, position)| v1::ProjectGroup {
            id: group.id.clone(),
            name: group.name.clone(),
            collapsed: inner.state.collapsed_project_groups.contains(&group.id),
            position,
            created_ms: group.created,
        })
        .collect()
}

/// A group by its id, or by its name, whatever the case.
pub(crate) fn find<'a>(config: &'a Config, wanted: &str) -> Option<&'a ProjectGroupConfig> {
    let wanted = wanted.trim();
    let groups = &config.project_groups;
    groups.iter().find(|group| group.id == wanted).or_else(|| groups.iter().find(|group| group.name.eq_ignore_ascii_case(wanted)))
}

/// A group's name as kept: one line, no control characters, at most
/// `NAME_CHARS`; refused when that leaves nothing, or when another group has
/// it.
fn name_of(config: &Config, name: &str, except: &str) -> Result<String, RequestError> {
    let name = crate::pipes::clean(name, NAME_CHARS);
    if name.is_empty() {
        return Err(RequestError::ProjectGroup("Give the group a name.".to_owned()));
    }
    if config.project_groups.iter().any(|group| group.id != except && group.name.eq_ignore_ascii_case(&name)) {
        return Err(RequestError::ProjectGroup(format!("There's already a group named {name}.")));
    }
    Ok(name)
}

fn known<'a>(config: &'a mut Config, id: &str) -> Result<&'a mut ProjectGroupConfig, RequestError> {
    config.project_groups.iter_mut().find(|group| group.id == id).ok_or(RequestError::NoProjectGroup)
}

/// An id no group has: random, so a deleted group's is never given again.
fn new_id(config: &Config) -> String {
    loop {
        let mut random = [0u8; 4];
        getrandom::fill(&mut random).expect("the system's random source");
        let id = format!("group-{}", crate::encoding::hex(&random));
        if !config.project_groups.iter().any(|group| group.id == id) {
            return id;
        }
    }
}

/// Takes a project out of whichever group lists it.
fn take_out(config: &mut Config, project: &str) {
    for group in &mut config.project_groups {
        group.projects.retain(|id| id != project);
    }
}

/// A request from the app about groups, as `connection::handle` gets it:
/// boxed, so `handle`'s stack holds none of these requests' futures.
pub(crate) fn request(
    factory: &Factory,
    request: v1::client_message::Body,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), RequestError>> + Send + '_>> {
    use v1::client_message::Body as Request;
    Box::pin(async move {
        match request {
            Request::CreateProjectGroup(request) => create(factory, &request.name, &request.project_id).await.map(drop),
            Request::RenameProjectGroup(request) => rename(factory, &request.group_id, &request.name).await.map(drop),
            Request::DeleteProjectGroup(request) => delete(factory, &request.group_id).await.map(drop),
            Request::SetProjectGroup(request) => set(factory, &request.project_id, &request.group_id).await.map(drop),
            Request::SetProjectGroupCollapsed(request) => set_collapsed(factory, &request.group_id, request.collapsed),
            Request::MoveProjectGroup(request) => move_before(factory, &request.group_id, &request.before_id).await,
            other => Err(RequestError::Account(v1::ErrorCode::InvalidRequest, format!("{other:?} isn't about groups."))),
        }
    })
}

/// CreateProjectGroup: a new group, first among the groups, with `project`
/// moved into it when given.
pub(crate) async fn create(factory: &Factory, name: &str, project: &str) -> Result<ProjectGroupConfig, RequestError> {
    let made = factory
        .edit_config(|config| {
            let name = name_of(config, name, "")?;
            if !project.is_empty() && config.project(project).is_none() {
                return Err(RequestError::UnknownProject(project.to_owned()));
            }
            take_out(config, project);
            let group = ProjectGroupConfig {
                id: new_id(config),
                name,
                created: crate::transcript::now_ms(),
                projects: if project.is_empty() { Vec::new() } else { vec![project.to_owned()] },
                other: Default::default(),
            };
            config.project_groups.insert(0, group.clone());
            Ok(group)
        })
        .await?;
    tracing::info!(group = %made.id, "a project group was made");
    Ok(made)
}

/// RenameProjectGroup: the group as it was, and its new name.
pub(crate) async fn rename(factory: &Factory, id: &str, name: &str) -> Result<(ProjectGroupConfig, String), RequestError> {
    factory
        .edit_config(|config| {
            let name = name_of(config, name, id)?;
            let group = known(config, id)?;
            let before = group.clone();
            group.name = name.clone();
            Ok((before, name))
        })
        .await
}

/// DeleteProjectGroup: its projects stay, outside any group. The group, and
/// how many projects it had.
pub(crate) async fn delete(factory: &Factory, id: &str) -> Result<(ProjectGroupConfig, usize), RequestError> {
    let deleted = factory
        .edit_config(|config| {
            known(config, id)?;
            let at = config.project_groups.iter().position(|group| group.id == id).unwrap_or_default();
            let group = config.project_groups.remove(at);
            let projects = group.projects.iter().filter(|project| config.project(project).is_some()).count();
            Ok((group, projects))
        })
        .await?;
    tracing::info!(group = %id, projects = deleted.1, "a project group was deleted; its projects stay");
    Ok(deleted)
}

/// SetProjectGroup: moves a project into a group, at its end, or out of any
/// (an empty `group`). The group it's in now, if any.
pub(crate) async fn set(factory: &Factory, project: &str, group: &str) -> Result<Option<ProjectGroupConfig>, RequestError> {
    factory
        .edit_config(|config| {
            if config.project(project).is_none() {
                return Err(RequestError::UnknownProject(project.to_owned()));
            }
            if group.is_empty() {
                take_out(config, project);
                return Ok(None);
            }
            known(config, group)?;
            take_out(config, project);
            let joined = known(config, group)?;
            joined.projects.push(project.to_owned());
            Ok(Some(joined.clone()))
        })
        .await
}

/// MoveProjectGroup: puts a group before another, or last (an empty
/// `before`). A `before` that isn't a group is a drag from a list that
/// changed meanwhile: refused, and nothing moves.
pub(crate) async fn move_before(factory: &Factory, id: &str, before: &str) -> Result<(), RequestError> {
    factory
        .edit_config(|config| {
            known(config, id)?;
            if before == id {
                return Ok(());
            }
            if !before.is_empty() && !config.project_groups.iter().any(|group| group.id == before) {
                return Err(RequestError::ProjectGroup("The list changed while you were dragging. Try again.".to_owned()));
            }
            let at = config.project_groups.iter().position(|group| group.id == id).unwrap_or_default();
            let group = config.project_groups.remove(at);
            let to = config.project_groups.iter().position(|group| group.id == before).unwrap_or(config.project_groups.len());
            config.project_groups.insert(to, group);
            Ok(())
        })
        .await
}

/// SetProjectGroupCollapsed: folded away or open, on every device.
pub(crate) fn set_collapsed(factory: &Factory, id: &str, collapsed: bool) -> Result<(), RequestError> {
    let mut inner = factory.lock();
    if !inner.config.project_groups.iter().any(|group| group.id == id) {
        return Err(RequestError::NoProjectGroup);
    }
    let changed = if collapsed {
        inner.state.collapsed_project_groups.insert(id.to_owned())
    } else {
        inner.state.collapsed_project_groups.remove(id)
    };
    if changed {
        factory.broadcast_workspace(&inner);
        factory.store.save_state(&inner.state)?;
    }
    Ok(())
}
