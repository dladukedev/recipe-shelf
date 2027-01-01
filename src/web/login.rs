use super::*;

#[derive(Deserialize)]
pub(super) struct Credentials {
    username: String,
    password: String,
    csrf: String,
}
pub(super) fn login_form<'a>(
    cx: &'a Cx,
    title: &'a str,
    heading: &'a str,
    action: &'a str,
    guest_access: bool,
) -> topcoat::Result<impl View + 'a> {
    let feedback = &topcoat::router::query_params::<FeedbackQuery>(cx)?.fields.0;
    let error = &feedback.error;
    let setup = action == "/setup";
    let username_error = match error.as_deref() {
        Some("username-length") if setup => Some("Enter a username of 1–64 characters."),
        Some("username-taken") if setup => Some("That username is already in use."),
        _ => None,
    };
    let password_error = setup && error.as_deref() == Some("password-length");
    let created = feedback.created.is_some();
    Ok(shell(
        cx,
        title.to_owned(),
        Child::new(view! {
            cx =>
            <section class="panel stack auth-panel">
                <div class="auth-heading">
                    <h1>(heading)</h1>
                </div>
                if feedback.password.as_deref() == Some("changed") {
                    snackbar(
                        message: "Password changed. Sign in with your new password."
                    )
                }
                if created {
                    snackbar(
                        message: "Administrator account created. Sign in to continue."
                    )
                }
                if error.as_deref() == Some("invalid") {
                    <p class="notice notice-error" role="alert">
                        "Use a unique username and a password of at least 8 characters."
                    </p>
                }
                if error.as_deref() == Some("credentials") {
                    <p class="notice notice-error" role="alert">
                        "The username or password is incorrect. Please try again."
                    </p>
                }
                if error.as_deref() == Some("throttled") {
                    <p class="notice notice-error" role="alert">
                        "Too many sign-in attempts. Wait five minutes and try again."
                    </p>
                }
                if !setup && crate::sso::enabled() {
                    <a class="button button-primary" href=(crate::sso::start_url(cx))>"Sign in with "(crate::sso::provider())</a>
                }
                if !crate::sso::only() {
                    <form method="post" action=(action) class="stack">
                        csrf_field()
                        <div class="field">
                            <label for="username">"Username"</label>
                            <input
                                class="control"
                                id="username"
                                name="username"
                                type="text"
                                autocomplete="username"
                                required=(true)
                                maxlength="64"
                                aria-invalid=(username_error.is_some().to_string())
                                aria-describedby=(if username_error.is_some() { "setup-username-error" } else { "" })
                            />
                            if let Some(message) = username_error {
                                <p class="field-error" id="setup-username-error" role="alert">(message)</p>
                            }
                        </div>
                        <div class="field">
                            <label for="password">"Password" if setup { <span class="muted">" (8+ characters)"</span> }</label>
                            <input
                                class="control"
                                id="password"
                                name="password"
                                type="password"
                                autocomplete=(if setup { "new-password" } else { "current-password" })
                                required=(true)
                                minlength=(if setup { "8" } else { "1" })
                                maxlength="1024"
                                aria-invalid=(password_error.to_string())
                                aria-describedby=(if password_error { "setup-password-error" } else { "" })
                            />
                            if password_error {
                                <p class="field-error" id="setup-password-error" role="alert">"Enter a password of 8–1024 bytes."</p>
                            }
                        </div>
                        <div class="button-row">
                            <button class="button button-primary" type="submit">
                                (if action == "/setup" {
                                    "Create administrator"
                                } else {
                                    "Sign in"
                                })
                            </button>
                            if guest_access {
                                <a class="button" href=(href!(crate::web::recipes::home))>"Continue as guest"</a>
                            }
                        </div>
                    </form>
                }
            </section>
        }),
        false,
    ))
}
#[page("/setup")]
pub(super) async fn setup_get(cx: &Cx) -> topcoat::Result<impl View> {
    if !db(cx, |a| a.needs_setup()).await.map_err(server_error)? {
        return Err(redirect(href!(crate::web::login::login_get).resolve(cx)).into());
    }
    login_form(
        cx,
        "Set up Recipe Shelf",
        "Set up Recipe Shelf",
        "/setup",
        false,
    )
}
#[page(POST "/setup")]
pub(super) async fn setup_post(cx: &Cx, Form(form): Form<Credentials>) -> topcoat::Result<()> {
    require_csrf(cx, &form.csrf)?;
    if !db(cx, |a| a.needs_setup()).await.map_err(server_error)? {
        return Err(see_other(href!(crate::web::login::login_get).resolve(cx)).into());
    }
    let username = form.username;
    let password = form.password;
    let setup = db(cx, move |a| {
        let user = a.setup(&username, &password)?;
        Ok(a.issue_session(user))
    })
    .await;
    match setup {
        Ok(Ok(login)) => {
            set_session(cx, &login.token);
            Err(see_other(href!(crate::web::recipes::home).resolve(cx)).into())
        }
        Ok(Err(error)) => {
            eprintln!("administrator created but session could not be issued: {error:#}");
            let location = href!(crate::web::login::login_get)
                .query([("created", "1")])
                .resolve(cx);
            Err(see_other(location).into())
        }
        Err(error) => {
            let code = field_failure(Err::<(), _>(error), "invalid")?.unwrap_or("invalid");
            let location = if db(cx, |a| a.needs_setup()).await.map_err(server_error)? {
                href!(crate::web::login::setup_get)
                    .query([("error", code)])
                    .resolve(cx)
            } else {
                href!(crate::web::login::login_get).resolve(cx)
            };
            Err(see_other(location).into())
        }
    }
}
#[page("/login")]
pub(super) async fn login_get(cx: &Cx) -> topcoat::Result<impl View> {
    if crate::sso::auto(cx) {
        return Err(topcoat::router::error::redirect(crate::sso::start_url(cx)).into());
    }
    if db(cx, |a| a.needs_setup()).await.map_err(server_error)? {
        return Err(redirect(href!(crate::web::login::setup_get).resolve(cx)).into());
    }
    let guest_access = !db(cx, |a| a.require_login()).await.map_err(server_error)?;
    login_form(cx, "Sign in", "Sign in", "/login", guest_access)
}
#[page(POST "/login")]
pub(super) async fn login_post(cx: &Cx, Form(form): Form<Credentials>) -> topcoat::Result<()> {
    if crate::sso::only() {
        return Err(forbidden().into());
    }
    require_csrf(cx, &form.csrf)?;
    let mut attempt = match login_attempt(cx) {
        Ok(attempt) => attempt,
        Err(_) => {
            return Err(see_other(
                href!(crate::web::login::login_get)
                    .query([("error", "throttled")])
                    .resolve(cx),
            )
            .into());
        }
    };
    let username = form.username;
    let password = form.password;
    match db(cx, move |a| a.login(&username, &password)).await {
        Ok(login) => {
            attempt.finish(true);
            set_session(cx, &login.token);
            Err(see_other(href!(crate::web::recipes::home).resolve(cx)).into())
        }
        Err(error) if error.is::<crate::domain_error::DomainError>() => {
            attempt.finish(false);
            Err(see_other(
                href!(crate::web::login::login_get)
                    .query([("error", "credentials")])
                    .resolve(cx),
            )
            .into())
        }
        Err(error) => Err(server_error(error)),
    }
}
#[page(POST "/logout")]
pub(super) async fn logout(cx: &Cx, Form(form): Form<CsrfOnly>) -> topcoat::Result<()> {
    require_csrf(cx, &form.csrf)?;
    if let Some(token) = session_token(cx) {
        db(cx, move |a| a.logout(&token))
            .await
            .map_err(server_error)?;
    }
    clear_session(cx);
    Err(see_other(href!(crate::web::login::login_get).resolve(cx)).into())
}
