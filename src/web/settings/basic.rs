use super::*;

#[page("/settings")]
pub(in crate::web) async fn settings(cx: &Cx) -> topcoat::Result<impl View> {
    let user = require_web_user(cx).await?;
    let feedback = &topcoat::router::query_params::<FeedbackQuery>(cx)?.fields.0;
    let selection = &topcoat::router::query_params::<SelectionQuery>(cx)?
        .fields
        .0;
    let error = feedback.error.as_deref().unwrap_or_default();
    let current_error = error == "current-password";
    let new_error = match error {
        "password-same" => Some("Choose a password different from your current password."),
        "password-length" => Some("Enter a new password of 8–1024 bytes."),
        _ => None,
    };
    let confirm_error = error == "password-match";
    let general_error = error == "password";
    let password_open = selection.modal == "password"
        || current_error
        || new_error.is_some()
        || confirm_error
        || general_error;

    Ok(view! {
        cx =>
        settings_frame(
            section: SettingsSection::Account,
            user: &user,
            <section class="panel panel-heading">
                <div>
                    <h2>"Account"</h2>
                    <p class="muted">
                        (user.username.as_str()) " · " (if user.is_admin { "Administrator" } else { "User" })
                    </p>
                </div>
                if crate::sso::enabled() {
                    if crate::sso::linked(cx) {
                        <span class="muted">"Linked to "(crate::sso::provider())</span>
                    } else if !crate::sso::only() {
                        <a class="button" href="/auth/oidc/login?link=1">"Link "(crate::sso::provider())</a>
                    }
                }
                if !crate::sso::only() {
                    <a class="button" href=(href!(settings).query([("modal", "password")]))
                    id="password-open" data-inline-dialog="password-dialog">"Change password"</a>
                }
            </section>
            if !crate::sso::only() {
                <dialog
                    id="password-dialog"
                    data-inline-dialog-opener="password-open"
                    class="modal"
                    open=(password_open)
                    aria-labelledby="password-dialog-title"
                >
                    <div class="panel-heading modal-heading">
                        <h2 id="password-dialog-title">"Change password"</h2>
                        <a
                            href=(href!(settings))
                            data-inline-dialog-close=(true)
                            class="button icon-button"
                            aria-label="Close dialog"
                        >
                            "×"
                        </a>
                    </div>
                    if general_error {
                        <p class="notice notice-error" role="alert">"Password change could not be saved. Sign in again and retry."</p>
                    }
                    <p class="muted modal-description">
                        "Changing your password signs you out on all devices."
                    </p>
                    <form
                        class="stack"
                        method="post"
                        action=(href!(crate::web::settings::basic::change_password))
                        data-password-form=(true)
                    >
                        csrf_field()
                        <input
                            type="hidden"
                            name="username"
                            value=(user.username.as_str())
                            autocomplete="username"
                        />
                        <div class="field">
                            <label for="current-password">"Current password"</label>
                            <input
                                class="control"
                                id="current-password"
                                name="current"
                                type="password"
                                autocomplete="current-password"
                                autofocus=(true)
                                required=(true)
                                maxlength="1024"
                                aria-invalid=((current_error).to_string())
                                aria-describedby=(if current_error { "current-error" } else { "" })
                            />
                            if current_error {
                                <p id="current-error" class="field-error" role="alert">"Check your current password and try again."</p>
                            }
                        </div>
                        <div class="field">
                            <label for="new-password">"New password"</label>
                            <input
                                class="control"
                                id="new-password"
                                name="password"
                                type="password"
                                autocomplete="new-password"
                                required=(true)
                                minlength="8"
                                maxlength="1024"
                                aria-invalid=((new_error.is_some()).to_string())
                                aria-describedby=(if new_error.is_some() { "new-error" } else { "" })
                            />
                            if let Some(message) = new_error {
                                <p id="new-error" class="field-error" role="alert">(message)</p>
                            }
                        </div>
                        <div class="field">
                            <label for="confirm-password">"Confirm new password"</label>
                            <input
                                class="control"
                                id="confirm-password"
                                name="confirm"
                                type="password"
                                autocomplete="new-password"
                                required=(true)
                                minlength="8"
                                maxlength="1024"
                                aria-invalid=((confirm_error).to_string())
                                aria-describedby=(if confirm_error { "confirm-error" } else { "" })
                            />
                            if confirm_error {
                                <p id="confirm-error" class="field-error" role="alert">"The new passwords do not match."</p>
                            }
                        </div>
                        <div class="button-row">
                            <button class="button button-primary" type="submit">"Update password"</button>
                            <a class="button" href=(href!(settings)) data-inline-dialog-close=(true)>"Cancel"</a>
                        </div>
                    </form>
                </dialog>
            }
        )
    })
}

#[derive(Deserialize)]
pub(in crate::web) struct PasswordForm {
    csrf: String,
    current: String,
    password: String,
    confirm: String,
}
#[page(POST "/settings/password")]
pub(in crate::web) async fn change_password(
    cx: &Cx,
    Form(form): Form<PasswordForm>,
) -> topcoat::Result<()> {
    require_csrf(cx, &form.csrf)?;
    if crate::sso::only() {
        return Err(forbidden().into());
    }
    let actor = web_user(cx).await?;
    if form.password != form.confirm {
        return Err(see_other(
            href!(crate::web::settings::basic::settings)
                .query([("error", "password-match")])
                .resolve(cx),
        )
        .into());
    }
    if let Some(error) = field_failure(
        db(cx, move |a| {
            a.change_password(&actor, &form.current, &form.password)
        })
        .await,
        "password",
    )? {
        return Err(see_other(
            href!(crate::web::settings::basic::settings)
                .query([("error", error)])
                .resolve(cx),
        )
        .into());
    }
    clear_session(cx);
    Err(see_other(
        href!(crate::web::login::login_get)
            .query([("password", "changed")])
            .resolve(cx),
    )
    .into())
}
