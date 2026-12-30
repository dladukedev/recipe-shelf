use super::*;

#[page("/settings/appearance")]
pub(in crate::web) async fn appearance(cx: &Cx) -> topcoat::Result<impl View> {
    let user = require_web_user(cx).await?;
    Ok(view! { cx =>
        settings_frame(
            section: SettingsSection::Appearance,
            user: &user,
            <section class="panel stack" aria-labelledby="appearance-title">
                <div class="panel-heading">
                    <h2 id="appearance-title">"Appearance"</h2>
                    <div class="button-row" role="group" aria-label="Color theme" data-theme-controls=(true) hidden=(true)>
                        <button type="button" class="button" data-theme-choice="light" aria-pressed="false">"Light"</button>
                        <button type="button" class="button" data-theme-choice="dark" aria-pressed="false">"Dark"</button>
                        <button type="button" class="button" data-theme-choice="system" aria-pressed="true">"System"</button>
                    </div>
                </div>
                <noscript><p class="muted">"The theme follows your device. Enable JavaScript to change it."</p></noscript>
                <label class="check-row" data-theme-controls=(true) hidden=(true)>
                    <input type="checkbox" data-custom-theme-toggle=(true) aria-controls="custom-theme-editor" />
                    "Use custom colors"
                </label>
                <div id="custom-theme-editor" class="stack theme-editor" data-custom-theme-editor=(true) hidden=(true)>
                    <p class="muted" id="custom-theme-format">"Pick a color or enter a six-digit hex code. Colors save in this browser."</p>
                    <div class="theme-palettes">
                        for (mode, title, colors) in [
                            ("light", "Light palette", [
                                ("foreground", "Text", "#111111"),
                                ("background", "Background", "#ffffff"),
                                ("accent", "Accent", "#2563eb"),
                                ("danger", "Danger", "#b42318"),
                            ]),
                            ("dark", "Dark palette", [
                                ("foreground", "Text", "#f2f2f2"),
                                ("background", "Background", "#161616"),
                                ("accent", "Accent", "#85adff"),
                                ("danger", "Danger", "#ff9b91"),
                            ]),
                        ] {
                            <fieldset class="theme-palette">
                                <legend>(title)</legend>
                                <div class="stack theme-fields">
                                    for (key, label, color) in colors {
                                        <div class="field">
                                            <label for=(format!("theme-{mode}-{key}"))>(label)</label>
                                            <div class="theme-color">
                                                <input class="control" type="color" value=(color) aria-label=(format!("{title} {label} picker"))
                                                    data-custom-theme-mode=(mode) data-custom-theme-color=(key) />
                                                <input class="control" id=(format!("theme-{mode}-{key}")) type="text" value=(color) maxlength="7"
                                                    aria-describedby="custom-theme-format" autocomplete="off" spellcheck="false"
                                                    data-custom-theme-mode=(mode) data-custom-theme-color=(key) />
                                            </div>
                                        </div>
                                    }
                                </div>
                            </fieldset>
                        }
                    </div>
                    <div><button class="button" type="button" data-custom-theme-reset=(true)>"Reset colors"</button></div>
                </div>
            </section>
        )
    })
}
