use super::*;

#[page("/settings/users")]
pub(in crate::web) async fn users_settings(cx: &Cx) -> topcoat::Result<impl View> {
    let user = require_web_admin(cx).await?;
    let actor = user.clone();
    let (people, require_login) = db(cx, move |a| Ok((a.users(&actor)?, a.require_login()?)))
        .await
        .map_err(server_error)?;
    let selection = &topcoat::router::query_params::<SelectionQuery>(cx)?
        .fields
        .0;
    let edit_id = i64::try_from(number(selection.edit.as_deref(), "edit", 0)?)
        .map_err(|_| bad_request("edit is out of range"))?;
    let deleting = if let Some(raw) = selection.delete.as_deref() {
        let id = raw
            .parse::<i64>()
            .map_err(|_| bad_request("Invalid user ID."))?;
        if id == user.id {
            return Err(forbidden().into());
        }
        Some(
            people
                .iter()
                .find(|person| person.id == id)
                .cloned()
                .ok_or_else(not_found)?,
        )
    } else {
        None
    };
    let editing = people.iter().find(|person| person.id == edit_id).cloned();
    let feedback = &topcoat::router::query_params::<FeedbackQuery>(cx)?.fields.0;
    let user_error = feedback.error.as_deref().unwrap_or_default();
    let username_error = match user_error {
        "username-length" => Some("Enter a username of 1–64 characters."),
        "username-taken" => Some("That username is already in use."),
        _ => None,
    };
    let password_error = user_error == "password-length";
    let opener = editing.as_ref().map_or_else(
        || "user-add".to_owned(),
        |user| format!("user-edit-{}", user.id),
    );
    let user_open = deleting.is_none()
        && (editing.is_some()
            || selection.add.is_some()
            || username_error.is_some()
            || password_error
            || user_error == "user");

    if edit_id != 0 && editing.is_none() {
        return Err(not_found().into());
    }
    Ok(view! {
        cx =>
        settings_frame(
            section: SettingsSection::Users,
            user: &user,
            <div class="stack">
                <section class="panel stack">
                    <div class="panel-heading">
                        <h2>"Users"</h2>
                        <a
                            class="button button-primary"
                            href=(href!(users_settings).query([("add", "1")]))
                            id="user-add"
                            data-modal-link="user-dialog"
                        >
                            "Add user"
                        </a>
                    </div>
                    <ul class="user-list">
                        for person in &people {
                            <li>
                                <div>
                                    <strong>(person.username.as_str())</strong>
                                    if person.id == user.id { " (you)" }
                                    <p class="muted">
                                        (if person.is_admin { "Administrator" } else { "User" })
                                    </p>
                                </div>
                                <div class="button-row">
                                    <a
                                        class="button button-secondary"
                                        id=(format!("user-edit-{}", person.id))
                                        aria-label=(format!("Edit {}", person.username))
                                        data-modal-link="user-dialog"
                                        href=(href!(crate::web::settings::users::users_settings).query(
                                            [("edit", person.id)],
                                        ))
                                    >
                                        "Edit"
                                    </a>
                                    if person.id != user.id {
                                        <a class="button button-danger" id=(format!("delete-user-{}", person.id))
                                            href=(href!(users_settings).query([("delete", person.id)]))
                                            data-route-dialog="delete-user-dialog"
                                            aria-label=(format!("Delete {}", person.username))>"Delete"</a>
                                    }
                                </div>
                            </li>
                        }
                    </ul>
                </section>
                <section class="panel stack">
                    <h2>"Guest access"</h2>
                    <form class="stack" method="post" action=(href!(save_access_settings))>
                        csrf_field()
                        <label class="check-row" for="allow-guests">
                            <input
                                id="allow-guests"
                                name="allow_guests"
                                type="checkbox"
                                value="true"
                                checked=(!require_login)
                                aria-describedby="allow-guests-help"
                            />
                            "Allow guest access"
                        </label>
                        <p class="muted" id="allow-guests-help">"Guests can browse recipes. Exports require sign-in."</p>
                        <div><button class="button button-primary" type="submit">"Save guest access"</button></div>
                    </form>
                </section>
                <dialog
                    id="user-dialog"
                    data-modal-opener=(opener)
                    class="modal"
                    data-modal=(true)
                    open=(user_open)
                    aria-labelledby="user-dialog-title"
                >
                    <div class="panel-heading modal-heading">
                        <h2 id="user-dialog-title">
                            (if editing.is_some() { "Edit user" } else { "Add user" })
                        </h2>
                        <a
                            class="button icon-button"
                            href=(href!(users_settings))
                            data-modal-close=(true)
                            aria-label="Close dialog"
                        >
                            "×"
                        </a>
                    </div>
                    if user_error == "user" {
                        <p class="notice notice-error" role="alert">
                            "The account could not be changed. Check that your account still has administrator access and review the changes."
                        </p>
                    }
                    <form
                        class="stack"
                        method="post"
                        action=(if editing.is_some() {
                            href!(crate::web::settings::users::update_user).resolve(cx)
                        } else {
                            href!(crate::web::settings::users::create_user).resolve(cx)
                        })
                    >
                        csrf_field()
                        if let Some(person) = &editing {
                            <input
                                type="hidden"
                                name="id"
                                value=(person.id.to_string())
                            />
                        }
                        <div class="field">
                            <label for="user-name">"Username"</label>
                            <input class="control" id="user-name" name="username" required=(true)
                                maxlength="64" autocomplete="username" autofocus=(true)
                                aria-invalid=(username_error.is_some().to_string())
                                aria-describedby=(if username_error.is_some() { "user-name-error" } else { "" })
                                value=(editing.as_ref().map_or("", |person| person.username.as_str())) />
                            if let Some(message) = username_error {
                                <p class="notice notice-error" id="user-name-error" role="alert">(message)</p>
                            }
                        </div>
                        if editing.as_ref().is_none_or(|person| person.id != user.id) {
                            <div class="field">
                                <label for="user-password">
                                    if editing.is_some() { "Reset password (optional)" } else {
                                        "Password" <span class="muted">" (8+ characters)"</span>
                                    }
                                </label>
                                <input class="control" id="user-password" name="password" type="password"
                                    minlength="8" maxlength="1024" required=(editing.is_none()) autocomplete="new-password"
                                    aria-invalid=(password_error.to_string())
                                    aria-describedby=(if password_error { "user-password-error" } else { "" }) />
                                if password_error {
                                    <p class="notice notice-error" id="user-password-error" role="alert">"Enter a password of 8–1024 bytes."</p>
                                }
                            </div>
                            <label class="check-row">
                                <input name="is_admin" type="checkbox" value="true"
                                    checked=(editing.as_ref().is_some_and(|person| person.is_admin)) />
                                "Administrator"
                            </label>
                        } else {
                            <p class="muted">"Change your password in "
                                <a class="text-link" href=(href!(crate::web::settings::basic::settings))>"Account"</a>"."</p>
                            <input type="hidden" name="is_admin" value="true" />
                        }
                        <div class="button-row">
                            <button class="button button-primary" type="submit">
                                (if editing.is_some() {
                                    "Save changes"
                                } else {
                                    "Add user"
                                })
                            </button>
                            <a
                                class="button button-secondary"
                                href=(href!(users_settings))
                                data-modal-close=(true)
                            >
                                "Cancel"
                            </a>
                        </div>
                    </form>
                </dialog>
                if let Some(person) = &deleting {
                    <dialog class="modal" id="delete-user-dialog" open=(true) aria-labelledby="delete-user-title" data-inline-dialog-opener=(format!("delete-user-{}", person.id))>
                        <div class="panel-heading modal-heading">
                            <h2 id="delete-user-title">"Delete user?"</h2>
                            <a class="button icon-button" href="/settings/users" data-inline-dialog-close=(true) aria-label="Close dialog">"×"</a>
                        </div>
                        <p class="modal-description"><strong>(person.username.as_str())</strong> " will lose access to Recipe Shelf."</p>
                        <form class="button-row" method="post" action=(href!(delete_user))>
                            csrf_field()
                            <input type="hidden" name="id" value=(person.id.to_string()) />
                            <a class="button" href="/settings/users" data-inline-dialog-close=(true) autofocus=(true)>"Cancel"</a>
                            <button class="button button-danger" type="submit">"Delete user"</button>
                        </form>
                    </dialog>
                }
            </div>
        )
    })
}

#[derive(Deserialize)]
pub(in crate::web) struct AccessSettingsForm {
    csrf: String,
    allow_guests: Option<bool>,
}

#[page(POST "/settings/users/access")]
pub(in crate::web) async fn save_access_settings(
    cx: &Cx,
    Form(form): Form<AccessSettingsForm>,
) -> topcoat::Result<()> {
    require_csrf(cx, &form.csrf)?;
    let actor = require_admin(cx).await?;
    db(cx, move |a| {
        a.set_require_login(&actor, !form.allow_guests.unwrap_or(false))
    })
    .await
    .map_err(server_error)?;
    Err(see_other(
        href!(users_settings)
            .query([("saved", "guest-access")])
            .resolve(cx),
    )
    .into())
}

#[derive(Deserialize)]
pub(in crate::web) struct NewUser {
    csrf: String,
    username: String,
    password: String,
    is_admin: Option<bool>,
}
#[page(POST "/settings/users")]
pub(in crate::web) async fn create_user(cx: &Cx, Form(form): Form<NewUser>) -> topcoat::Result<()> {
    require_csrf(cx, &form.csrf)?;
    let actor = require_admin(cx).await?;
    let NewUser {
        username,
        password,
        is_admin,
        ..
    } = form;
    if let Some(error) = field_failure(
        db(cx, move |a| {
            a.create_user(&actor, &username, &password, is_admin.unwrap_or(false))
        })
        .await,
        "user",
    )? {
        return Err(see_other(
            href!(crate::web::settings::users::users_settings)
                .query([("error", error)])
                .resolve(cx),
        )
        .into());
    }
    Err(see_other(
        href!(crate::web::settings::users::users_settings)
            .query([("saved", "user-added")])
            .resolve(cx),
    )
    .into())
}

#[derive(Deserialize)]
pub(in crate::web) struct UpdateUserForm {
    csrf: String,
    id: i64,
    username: String,
    password: Option<String>,
    is_admin: Option<bool>,
}
#[page(POST "/settings/users/update")]
pub(in crate::web) async fn update_user(
    cx: &Cx,
    Form(form): Form<UpdateUserForm>,
) -> topcoat::Result<()> {
    require_csrf(cx, &form.csrf)?;
    let actor = require_admin(cx).await?;
    let id = form.id;
    let result = db(cx, move |a| {
        a.update_user(
            &actor,
            id,
            &form.username,
            form.password.as_deref().filter(|p| !p.is_empty()),
            form.is_admin.unwrap_or(false),
        )
    })
    .await;
    Err(
        see_other(if let Some(error) = field_failure(result, "user")? {
            href!(users_settings)
                .query([("edit", id.to_string()), ("error", error.to_owned())])
                .resolve(cx)
        } else {
            "/settings/users?saved=user-updated".to_owned()
        })
        .into(),
    )
}
#[page(POST "/settings/users/delete")]
pub(in crate::web) async fn delete_user(cx: &Cx, Form(form): Form<IdForm>) -> topcoat::Result<()> {
    require_csrf(cx, &form.csrf)?;
    let actor = require_admin(cx).await?;
    let result = db(cx, move |a| a.delete_user(&actor, form.id)).await;
    Err(see_other(if accepted(result)? {
        "/settings/users?saved=user-deleted"
    } else {
        "/settings/users?error=delete-user"
    })
    .into())
}
