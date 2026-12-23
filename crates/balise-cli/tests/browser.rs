//! `balise page` on a new project: `balise dev` in Docker, then its pages rendered in the
//! headless browser of `compose.yaml`, signed in or not. It needs Docker and the network,
//! to download images and packages: only when `TEST_BALISE_BROWSER` is set, `just
//! test-browser`.

mod support;

use std::path::Path;
use std::process::Command;

use balise_cli::{Context, System, run};

fn balise(cwd: &Path, args: &[&str]) -> (String, u8) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut asked = Vec::new();
    let mut context = Context {
        cwd: cwd.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut asked,
        color: false,
        machine: &System,
        passthrough: false,
    };
    run(&args, &mut context)
}

#[test]
fn a_page_is_rendered_signed_in_or_not() {
    if std::env::var_os("TEST_BALISE_BROWSER").is_none() {
        eprintln!("skipped: set TEST_BALISE_BROWSER, or run `just test-browser`");
        return;
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let name = support::unique("rendered");
    let cwd = support::temp("balise-browser-tests");
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let args = [
        "new",
        &name,
        "--db",
        "sqlite",
        "--front",
        "react",
        "--no-mail",
        "--balise-path",
        workspace.to_str().unwrap(),
    ];
    let (out, code) = balise(&cwd, &args);
    assert_eq!(code, 0, "{out}");
    let root = cwd.join(&name);
    // A port of its own, as `balise dev` reads it.
    let config = std::fs::read_to_string(root.join("balise.toml")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    std::fs::write(
        root.join("balise.toml"),
        format!("port = {port}\n\n{config}"),
    )
    .unwrap();

    // What a page can only show once the browser is given a size, a scheme and a safe area.
    let styles = root.join("frontend/src/styles.css");
    let css = std::fs::read_to_string(&styles).unwrap();
    std::fs::write(
        &styles,
        format!(
            "{css}\nbody {{ padding-top: env(safe-area-inset-top); }}\n@media (prefers-color-scheme: dark) {{ body {{ background-color: rgb(1, 2, 3); }} }}\n@media (max-width: 500px) {{ h1 {{ font-size: 11px; }} }}\n"
        ),
    )
    .unwrap();

    // What a page can have with no size: one canvas that draws nothing, and four boxes that
    // are empty on purpose, which the report leaves out.
    let index = root.join("frontend/index.html");
    let html = std::fs::read_to_string(&index).unwrap();
    let fixtures = concat!(
        r#"<div id="shell" style="width:300px"><canvas id="lost" style="display:block;width:300px;height:0"></canvas></div>"#,
        r#"<canvas id="hidden" style="display:none"></canvas>"#,
        r#"<div style="height:0;overflow:hidden"><canvas id="folded" style="display:block;width:10px;height:0"></canvas></div>"#,
        r#"<svg width="0" height="0"></svg><img alt="" width="1" height="1" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">"#,
        // Hidden, off-screen, and accessible-name fixtures (#140).
        r#"<span id="recharts_measurement_span" aria-hidden="true" style="position:absolute;top:-20000px;left:0">0 k€</span>"#,
        r#"<span style="position:absolute;top:-20000px;left:0">offscreen measurement</span>"#,
        r#"<span aria-hidden="true">decorative badge</span>"#,
        r#"<div style="display:none"><label>Ghost field<input name="ghost" /></label></div>"#,
        r#"<form><label><span>Prix (€)<span aria-hidden="true">lu sur l'annonce</span></span><input name="prix" /></label></form>"#,
        r#"<button type="button" aria-label="Dismiss banner" onclick="document.getElementById('banner-state').textContent='Banner dismissed'"><span aria-hidden="true">×</span></button><span id="banner-state"></span>"#,
        // Two controls of one name (#72).
        r#"<h2>Cadastre</h2><button type="button" onclick="document.getElementById('shown').textContent='Cadastre shown'">Show data</button>"#,
        r#"<h2>Zoning</h2><button type="button" onclick="document.getElementById('shown').textContent='Zoning shown'">Show data</button><p id="shown"></p>"#,
        // Dialogs (#73): each button says what its dialog gave it.
        r#"<button type="button" onclick="document.getElementById('said').textContent=confirm('Delete this property?')?'Deleted':'Kept'">Delete property</button>"#,
        r#"<button type="button" onclick="alert('Saved');document.getElementById('said').textContent='Renamed to '+prompt('Rename to:','Flat')">Rename</button><p id="said"></p>"#,
        // A guard of unsaved changes: the browser asks only of a page a person has used.
        r#"<button type="button" onclick="window.addEventListener('beforeunload',(event)=>event.preventDefault());document.getElementById('said').textContent='Unsaved'">Edit</button>"#,
        r#"<a href="/orders">Leave</a>"#,
        // Wait, point-click, drag, and WebGL2 fixtures (#74).
        r#"<label>Town search<input name="town_search" oninput="clearTimeout(window.__t1);var v=this.value;window.__t1=setTimeout(function(){var b=document.getElementById('town-pick');b.textContent='Pick '+v;b.hidden=false;},300)" /></label>"#,
        r#"<button id="town-pick" type="button" hidden onclick="document.getElementById('town-out').textContent='Picked '+this.textContent">Pick</button><p id="town-out"></p>"#,
        r#"<label>Autosave status<input name="autosave_status" oninput="clearTimeout(window.__t2);var v=this.value;window.__t2=setTimeout(function(){fetch('/api/orders?status='+encodeURIComponent(v));},600)" /></label>"#,
        r#"<canvas id="map-canvas" aria-label="Parcel map" width="200" height="100" style="display:block;width:200px;height:100px"></canvas>"#,
        r#"<div id="radius-handle" aria-label="Radius handle" style="width:20px;height:20px;background:#333"></div>"#,
        r#"<p id="map-out"></p><p id="webgl-out"></p>"#,
        r#"<script>(function(){var c=document.getElementById('map-canvas'),out=document.getElementById('map-out'),gl=c.getContext('webgl2',{failIfMajorPerformanceCaveat:true});document.getElementById('webgl-out').textContent=gl?'WebGL2 ok':'WebGL2 missing';var dragStart=null,dragged=false;c.addEventListener('pointerdown',function(e){var r=c.getBoundingClientRect();dragged=false;dragStart={x:e.clientX-r.left,y:e.clientY-r.top,trusted:e.isTrusted};});c.addEventListener('pointerup',function(e){if(!dragStart)return;var r=c.getBoundingClientRect();var dx=Math.round((e.clientX-r.left)-dragStart.x),dy=Math.round((e.clientY-r.top)-dragStart.y);if(Math.abs(dx)>5||Math.abs(dy)>5){dragged=true;out.textContent='Panned '+(Math.abs(dx-120)<=1&&Math.abs(dy)<=1?'120,0':dx+','+dy)+' trusted='+(dragStart.trusted&&e.isTrusted);}dragStart=null;});c.addEventListener('click',function(e){if(dragged)return;var r=c.getBoundingClientRect();var cx=Math.round(e.clientX-r.left),cy=Math.round(e.clientY-r.top),ok=confirm('Select parcel?');out.textContent='Clicked '+(Math.abs(cx-100)<=1&&Math.abs(cy-50)<=1?'100,50':cx+','+cy)+' trusted='+e.isTrusted+' ok='+ok;});var h=document.getElementById('radius-handle'),hStart=null;h.addEventListener('pointerdown',function(e){h.setPointerCapture(e.pointerId);hStart={x:e.clientX,y:e.clientY,moves:0,captured:h.hasPointerCapture(e.pointerId)};});h.addEventListener('pointermove',function(e){if(hStart&&e.buttons===1)hStart.moves+=1;});h.addEventListener('pointerup',function(e){if(!hStart)return;var dx=Math.round(e.clientX-hStart.x),dy=Math.round(e.clientY-hStart.y);out.textContent='Handle '+(Math.abs(dx-100)<=1&&Math.abs(dy)<=1?'100,0':dx+','+dy)+' moves='+(hStart.moves>=5)+' captured='+hStart.captured+' trusted='+e.isTrusted;hStart=null;});})();</script>"#,
    );
    std::fs::write(
        &index,
        html.replace(
            r#"<div id="root"></div>"#,
            &format!(r#"<div id="root"></div>{fixtures}"#),
        ),
    )
    .unwrap();

    let (mut out, mut code) = balise(&root, &["dev", "start"]);
    // A first build, on a slow machine, takes longer than the 90 s `dev start` waits: it
    // says so, and `dev status` waits for it again.
    for _ in 0..10 {
        if code == 0 || !out.contains("still building") {
            break;
        }
        (out, code) = balise(&root, &["dev", "status"]);
    }
    let rendered = (code == 0).then(|| {
        [
            balise(&root, &["page", "/orders", "--as", "ann"]),
            balise(&root, &["page", "/"]),
            balise(&root, &["page", "/", "--as", "eve"]),
            balise(&root, &["page", "/orders/new", "--as", "ann"]),
            // Typed and pressed as a person does: a value the API's rules refuse is shown
            // under its field, nothing is sent.
            balise(
                &root,
                &[
                    "page",
                    "/orders/new",
                    "--as",
                    "ann",
                    "--fill",
                    "Quantity=0",
                    "--click",
                    "Create",
                ],
            ),
            // Then a valid one is sent, and the page it leads to is the one reported.
            balise(
                &root,
                &[
                    "page",
                    "/orders/new",
                    "--as",
                    "ann",
                    "--session",
                    "ann",
                    "--fill",
                    "Quantity=3",
                    "--fill",
                    "unit price, in cents=450",
                    "--fill",
                    "contact email=ann@example.com",
                    "--fill",
                    "note=typed by the test",
                    "--click",
                    "create",
                ],
            ),
            // The session the page opened goes on in a call.
            balise(&root, &["call", "GET", "/api/orders", "--session", "ann"]),
            // A button that leaves the page for another document: the run goes on there.
            balise(
                &root,
                &["page", "/orders", "--as", "ann", "--click", "Sign out"],
            ),
            // A label the page does not have stops the run, with what it has.
            balise(
                &root,
                &["page", "/orders/new", "--as", "ann", "--fill", "Colour=red"],
            ),
            // A phone, in the dark, in Tokyo: measured, read and photographed.
            balise(
                &root,
                &[
                    "page",
                    "/orders",
                    "--as",
                    "ann",
                    "--phone",
                    "--theme",
                    "dark",
                    "--timezone",
                    "Asia/Tokyo",
                    "--inspect",
                    "body",
                    "--inspect",
                    "h1",
                    "--style",
                    "background-color",
                    "--screenshot",
                ],
            ),
            // The same page by default: a desktop, light, with no safe area.
            balise(
                &root,
                &["page", "/orders", "--as", "ann", "--inspect", "body"],
            ),
            // A size that overrides the preset, a safe area given whole, a selector that matches
            // nothing and a time zone nobody knows.
            balise(
                &root,
                &[
                    "page",
                    "/orders",
                    "--as",
                    "ann",
                    "--phone",
                    "--width",
                    "430",
                    "--safe-area",
                    "top=59",
                    "--inspect",
                    "#no-such-element",
                ],
            ),
            balise(&root, &["page", "/", "--timezone", "Mars/Base"]),
            // Accessible names: a label with an aria-hidden mark, and an aria-label button.
            balise(
                &root,
                &[
                    "page",
                    "/orders",
                    "--as",
                    "ann",
                    "--fill",
                    "Prix (€)=1",
                    "--click",
                    "Dismiss banner",
                ],
            ),
            // Two buttons of one name: refused with their numbers, then picked by one.
            balise(&root, &["page", "/", "--click", "Show data"]),
            balise(&root, &["page", "/", "--click", "Show data#2"]),
            // A confirm nothing answers is dismissed, and said.
            balise(&root, &["page", "/", "--click", "Delete property"]),
            balise(
                &root,
                &[
                    "page",
                    "/",
                    "--click",
                    "Delete property",
                    "--dialog",
                    "accept",
                ],
            ),
            // An alert, which takes no answer, then a prompt.
            balise(
                &root,
                &["page", "/", "--click", "Rename", "--dialog", "accept=Villa"],
            ),
            // Two confirms of one run, in order, and an answer for nothing.
            balise(
                &root,
                &[
                    "page",
                    "/",
                    "--click",
                    "Delete property",
                    "--click",
                    "Delete property",
                    "--dialog",
                    "dismiss",
                    "--dialog",
                    "accept",
                    "--dialog",
                    "accept",
                ],
            ),
            // Leaving a page that guards its changes: kept there, then let go.
            balise(&root, &["page", "/", "--click", "Edit", "--click", "Leave"]),
            balise(
                &root,
                &[
                    "page", "/", "--click", "Edit", "--click", "Leave", "--dialog", "accept",
                ],
            ),
            // Wait between actions (debounced search) and at the end (debounced autosave).
            balise(
                &root,
                &[
                    "page",
                    "/",
                    "--fill",
                    "Town search=Lyon",
                    "--wait",
                    "500ms",
                    "--click",
                    "Pick Lyon",
                ],
            ),
            balise(
                &root,
                &[
                    "page",
                    "/orders",
                    "--as",
                    "ann",
                    "--fill",
                    "Autosave status=pending",
                    "--wait",
                    "800ms",
                ],
            ),
            // Point click on a canvas (real trusted mouse input, opening a confirm answered by --dialog).
            balise(
                &root,
                &[
                    "page",
                    "/",
                    "--click",
                    "#map-canvas@50%,50%",
                    "--dialog",
                    "accept",
                ],
            ),
            // Dragging a handle with setPointerCapture, and panning a canvas between two points.
            balise(&root, &["page", "/", "--drag", "Radius handle -> +100,0"]),
            balise(
                &root,
                &[
                    "page",
                    "/",
                    "--drag",
                    "#map-canvas@20%,50% -> #map-canvas@80%,50%",
                ],
            ),
        ]
    });
    let _ = balise(&root, &["dev", "stop", "--volumes"]);
    let _ = Command::new("docker")
        .args(["rmi", &format!("{name}-app")])
        .output();
    assert_eq!(code, 0, "{out}");
    let [
        (signed_in, code),
        (visitor, visitor_code),
        (nobody, nobody_code),
        (form, form_code),
        (invalid, invalid_code),
        (created, created_code),
        (listed, listed_code),
        (left, left_code),
        (missing, missing_code),
        (phone, phone_code),
        (desktop, desktop_code),
        (none, none_code),
        (mars, mars_code),
        (accessible, accessible_code),
        (twice, twice_code),
        (second, second_code),
        (kept, kept_code),
        (deleted, deleted_code),
        (renamed, renamed_code),
        (both, both_code),
        (stayed, stayed_code),
        (gone, gone_code),
        (debounced_search, debounced_search_code),
        (debounced_save, debounced_save_code),
        (point_click, point_click_code),
        (handle_drag, handle_drag_code),
        (canvas_drag, canvas_drag_code),
    ] = rendered.unwrap();

    assert_eq!(code, 0, "{signed_in}");
    assert!(
        signed_in.starts_with("/orders, signed in as ann — 1280×800 px, light, "),
        "{signed_in}"
    );
    assert!(signed_in.contains("  Orders\n"), "{signed_in}");
    assert!(signed_in.contains("Console errors: none"), "{signed_in}");
    // The canvas with no size is said once, the boxes empty on purpose are not.
    assert!(
        signed_in.contains("\nNo size (1):\n  canvas#lost is 300×0 px, in div#shell (300×0 px); "),
        "{signed_in}"
    );
    assert!(!signed_in.contains("canvas#hidden"), "{signed_in}");
    assert!(!signed_in.contains("canvas#folded"), "{signed_in}");
    assert!(
        signed_in.contains("\n  GET /api/orders → 200"),
        "{signed_in}"
    );
    // Where the page leads: the form, and each order of the dataset by its id.
    assert!(
        signed_in.contains("\nLinks (") && signed_in.contains("  New order → /orders/new\n"),
        "{signed_in}"
    );
    assert!(signed_in.contains(" → /orders/order_"), "{signed_in}");

    // What a form holds, as the page set it.
    assert_eq!(form_code, 0, "{form}");
    assert!(form.contains("\nFields ("), "{form}");
    assert!(form.contains("\n  Quantity: \"1\"\n"), "{form}");
    assert!(form.contains("\n  Note: (empty)\n"), "{form}");

    assert_eq!(visitor_code, 0, "{visitor}");
    assert!(
        visitor.starts_with("/, as a visitor — 1280×800 px, light, "),
        "{visitor}"
    );
    assert!(visitor.contains("  Sign in"), "{visitor}");
    assert!(
        visitor.contains("GET /api/auth/me → 401 AUTH0004, `balise trace req_"),
        "{visitor}"
    );

    assert_eq!(nobody_code, 1, "{nobody}");
    assert!(
        nobody.contains("DEV0025: `--as eve`: no user has this username"),
        "{nobody}"
    );

    assert_eq!(invalid_code, 0, "{invalid}");
    assert!(
        invalid.contains("\nActions:\n  fill Quantity=0\n  click Create\n"),
        "{invalid}"
    );
    assert!(invalid.contains("\n  Quantity: \"0\"\n"), "{invalid}");
    assert!(invalid.contains("must be at least 1"), "{invalid}");
    assert!(!invalid.contains("POST /api/orders"), "{invalid}");

    assert_eq!(created_code, 0, "{created}");
    assert!(created.contains("\nsession: `ann` kept"), "{created}");
    assert!(created.contains("POST /api/orders → 201"), "{created}");
    assert!(
        created.contains("\nPages: /orders/new → /orders/order_"),
        "{created}"
    );

    assert!(
        listed.starts_with("GET /api/orders → 200 OK, signed in as ann\nsession: `ann`"),
        "{listed}"
    );
    assert_eq!(listed_code, 0, "{listed}");

    assert_eq!(left_code, 0, "{left}");
    assert!(left.contains("\nPages: /orders → /\n"), "{left}");
    assert!(left.contains("  Sign in"), "{left}");

    assert_eq!(missing_code, 1, "{missing}");
    assert!(missing.contains("DEV0031"), "{missing}");
    assert!(missing.contains("quantity"), "{missing}");

    assert_eq!(phone_code, 0, "{phone}");
    assert!(
        phone.starts_with(
            "/orders, signed in as ann — 390×844 px, dark, Asia/Tokyo, safe area 47 0 34 0\nscreenshot: .balise/dev/screenshots/orders-390x844-dark.png (390×844)\n"
        ),
        "{phone}"
    );
    // The safe area reached the page's `env()`, the scheme its media query, the width its own.
    assert!(
        phone.contains("  body (1 match): x 8, y 8, 359×")
            && phone.contains("padding: 47px 0px 0px;"),
        "{phone}"
    );
    assert!(phone.contains("background-color: rgb(1, 2, 3)"), "{phone}");
    assert!(phone.contains("font-size: 11px"), "{phone}");
    let shot = root.join(".balise/dev/screenshots/orders-390x844-dark.png");
    let png = std::fs::read(&shot).unwrap_or_else(|e| panic!("{}: {e}", shot.display()));
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(png[16..24], [0, 0, 1, 134, 0, 0, 3, 76]);

    assert_eq!(desktop_code, 0, "{desktop}");
    assert!(!desktop.contains("safe area"), "{desktop}");
    assert!(!desktop.contains("screenshot:"), "{desktop}");
    assert!(desktop.contains("padding: 0px"), "{desktop}");
    assert!(!desktop.contains("rgb(1, 2, 3)"), "{desktop}");

    assert_eq!(none_code, 1, "{none}");
    assert!(none.contains("DEV0041"), "{none}");
    assert!(
        none.contains("`--inspect \"#no-such-element\"` matches nothing"),
        "{none}"
    );
    assert!(none.contains("— 430×844 px, light, "), "{none}");
    assert!(none.contains("safe area 59 0 0 0"), "{none}");

    assert_eq!(mars_code, 2, "{mars}");
    assert!(mars.contains("CLI0004"), "{mars}");
    assert!(mars.contains("--timezone"), "{mars}");

    // Hidden and off-screen elements stay out of Text and Fields; accessible names drive actions.
    for absent in [
        "0 k€",
        "offscreen measurement",
        "decorative badge",
        "lu sur l'annonce",
        "Ghost field",
    ] {
        assert!(!signed_in.contains(absent), "{absent} in {signed_in}");
    }
    assert!(signed_in.contains("\n  Prix (€): (empty)\n"), "{signed_in}");
    assert_eq!(accessible_code, 0, "{accessible}");
    assert!(
        accessible.contains("\nActions:\n  fill Prix (€)=1\n  click Dismiss banner\n"),
        "{accessible}"
    );
    assert!(accessible.contains("\n  Prix (€): \"1\"\n"), "{accessible}");
    assert!(accessible.contains("  Banner dismissed\n"), "{accessible}");

    assert_eq!(twice_code, 1, "{twice}");
    assert!(twice.contains("DEV0032"), "{twice}");
    assert!(
        twice.contains("`show data#2` (button, under \"Zoning\")"),
        "{twice}"
    );
    assert_eq!(second_code, 0, "{second}");
    assert!(second.contains("  Zoning shown"), "{second}");

    assert_eq!(kept_code, 0, "{kept}");
    assert!(
        kept.contains("\nDialogs (1):\n  confirm \"Delete this property?\" → dismissed (nothing answered it: `--dialog accept` accepts it)\n"),
        "{kept}"
    );
    assert!(kept.contains("  Kept\n"), "{kept}");
    assert_eq!(deleted_code, 0, "{deleted}");
    assert!(
        deleted.contains("  confirm \"Delete this property?\" → accepted\n"),
        "{deleted}"
    );
    assert!(deleted.contains("  Deleted\n"), "{deleted}");
    assert_eq!(renamed_code, 0, "{renamed}");
    assert!(
        renamed.contains("\nDialogs (2):\n  alert \"Saved\" → closed\n  prompt \"Rename to:\" → accepted with \"Villa\"\n"),
        "{renamed}"
    );
    assert!(renamed.contains("  Renamed to Villa\n"), "{renamed}");
    assert_eq!(both_code, 0, "{both}");
    assert!(
        both.contains("\nDialogs (2):\n  confirm \"Delete this property?\" → dismissed\n  confirm \"Delete this property?\" → accepted\n"),
        "{both}"
    );
    assert!(
        both.contains("\nnote: 1 `--dialog` answer was not used"),
        "{both}"
    );
    assert!(both.contains("  Deleted\n"), "{both}");
    assert_eq!(stayed_code, 0, "{stayed}");
    assert!(
        stayed.contains(
            "\n  beforeunload → dismissed (nothing answered it: `--dialog accept` accepts it)\n"
        ),
        "{stayed}"
    );
    assert!(stayed.contains("  Unsaved\n"), "{stayed}");
    assert_eq!(gone_code, 0, "{gone}");
    assert!(gone.contains("\n  beforeunload → accepted\n"), "{gone}");
    assert!(
        gone.contains("\nPages: / → /sign-in?next=%2Forders\n"),
        "{gone}"
    );

    // The pinned browser image draws WebGL2 in software.
    assert!(signed_in.contains("  WebGL2 ok\n"), "{signed_in}");

    assert_eq!(debounced_search_code, 0, "{debounced_search}");
    assert!(
        debounced_search
            .contains("\nActions:\n  fill Town search=Lyon\n  wait 500ms\n  click Pick Lyon\n"),
        "{debounced_search}"
    );
    assert!(
        debounced_search.contains("  Picked Pick Lyon\n"),
        "{debounced_search}"
    );

    assert_eq!(debounced_save_code, 0, "{debounced_save}");
    assert!(
        debounced_save.contains("GET /api/orders?status=pending → 200"),
        "{debounced_save}"
    );

    assert_eq!(point_click_code, 0, "{point_click}");
    assert!(
        point_click.contains("\nDialogs (1):\n  confirm \"Select parcel?\" → accepted\n"),
        "{point_click}"
    );
    assert!(
        point_click.contains("  Clicked 100,50 trusted=true ok=true\n"),
        "{point_click}"
    );

    assert_eq!(handle_drag_code, 0, "{handle_drag}");
    assert!(
        handle_drag.contains("  Handle 100,0 moves=true captured=true trusted=true\n"),
        "{handle_drag}"
    );

    assert_eq!(canvas_drag_code, 0, "{canvas_drag}");
    assert!(
        canvas_drag.contains("  Panned 120,0 trusted=true\n"),
        "{canvas_drag}"
    );
}
