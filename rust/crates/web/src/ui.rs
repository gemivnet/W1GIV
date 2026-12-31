//! Small shared pieces (port of web/src/components/ui.tsx): segmented control, mock marker, loading and error states,
//! page header, notes (what just happened) and the one question dialog.
use crate::api::{ApiError, ApiResult};
use crate::components::icon::Icon;
use crate::util::*;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::{cell::RefCell, future::Future, pin::Pin, rc::Rc};
use wasm_bindgen::JsCast;

pub const PHONE: &str = "(max-width: 820px)";
/// True below 820 px (the phone layout in styles.css), kept current as the window resizes.
pub fn use_narrow() -> Signal<bool> {
    let s = RwSignal::new(matches_media(PHONE));
    listen(&win(), "resize", move |_: web_sys::Event| {
        s.set(matches_media(PHONE))
    });
    s.into()
}

#[component]
pub fn Seg(
    #[prop(into)] value: Signal<String>,
    options: Vec<(String, String)>,
    #[prop(into)] on_change: Callback<String>,
    #[prop(into)] label: String,
    #[prop(optional)] large: bool,
) -> impl IntoView {
    view! {
        <div class=if large { "ss-seg lg" } else { "ss-seg" } role="group" aria-label=label>
            {options.into_iter().map(|(v, l)| { let (v2, v3) = (v.clone(), v.clone()); view! {
                <button type="button" aria-pressed=move || (value.get() == v2).to_string() on:click=move |_| on_change.run(v3.clone())>{l}</button>
            } }).collect_view()}
        </div>
    }
}
/// Options from plain strings.
pub fn opts(list: &[&str]) -> Vec<(String, String)> {
    list.iter()
        .map(|s| (s.to_string(), s.to_string()))
        .collect()
}

/// MOCK MARKER. A panel that shows invented data (see sources.rs) wears this chip.
#[component]
pub fn Mock(#[prop(optional, into)] what: String) -> impl IntoView {
    let title = if what.is_empty() {
        "Not connected yet: this is mock data".to_string()
    } else {
        format!("{what} is not connected yet: this is mock data")
    };
    view! { <span class="ss-tag" title=title>"Mock data"</span> }
}
#[component]
pub fn Loading(#[prop(default = "Loading")] what: &'static str) -> impl IntoView {
    view! { <div class="ss-empty">{what}"…"</div> }
}
#[component]
pub fn Failed(
    #[prop(into)] error: String,
    #[prop(optional)] retry: Option<Callback<()>>,
) -> impl IntoView {
    view! { <div class="ss-banner ss-bad" role="alert"><p>"Could not load: "{error}</p>{retry.map(|r| view! { <button class="ss-btn" on:click=move |_| r.run(())>"Try again"</button> })}</div> }
}
#[component]
pub fn PageHeader(
    #[prop(into)] title: String,
    #[prop(optional, into)] sub: String,
    #[prop(optional)] sub_node: Option<AnyView>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <header class="ss-pagehead">
            <div><h1>{title}</h1>{(!sub.is_empty() || sub_node.is_some()).then(|| view! { <p>{sub}{sub_node}</p> })}</div>
            {children.map(|c| view! { <div class="ss-row">{c()}</div> })}
        </header>
    }
}

// ── loading data ──
#[derive(Clone, Debug)]
pub struct LoadState<T> {
    pub data: Option<T>,
    pub error: Option<String>,
    pub stale: Option<String>,
    pub loading: bool,
}
pub struct Load<T: Send + Sync + 'static> {
    pub state: RwSignal<LoadState<T>>,
    tick: RwSignal<u32>,
}
impl<T: Send + Sync + 'static> Clone for Load<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Send + Sync + 'static> Copy for Load<T> {}
impl<T: Clone + Send + Sync + 'static> Load<T> {
    pub fn reload(&self) {
        self.tick.supdate(|t| *t += 1);
    }
    pub fn data(&self) -> Option<T> {
        self.state.get().data
    }
    pub fn reloader(&self) -> Callback<()> {
        let l = *self;
        Callback::new(move |_| l.reload())
    }
}
/// Load once, and again when a signal read in `f` changes or `reload` is called. A refetch that fails keeps the last good
/// data and says so in `stale`; `error` means there is nothing to show.
pub fn use_load<T, Fut>(f: impl Fn() -> Fut + 'static) -> Load<T>
where
    T: Clone + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<T>> + 'static,
{
    let state = RwSignal::new(LoadState {
        data: None,
        error: None,
        stale: None,
        loading: true,
    });
    let tick = RwSignal::new(0u32);
    let seq = Rc::new(std::cell::Cell::new(0u32));
    Effect::new(move |_| {
        tick.get();
        let fut = f();
        // with data on screen nobody is told: what shows it would be built again from the same data, for nothing
        if state.with_untracked(|s| s.data.is_some()) {
            state.update_untracked(|s| s.loading = true);
        } else {
            state.update(|s| s.loading = true);
        }
        let g = seq.get() + 1;
        seq.set(g);
        let seq = seq.clone();
        spawn_local(async move {
            let r = fut.await;
            if seq.get() != g {
                return;
            }
            match r {
                Ok(d) => state.sset(LoadState {
                    data: Some(d),
                    error: None,
                    stale: None,
                    loading: false,
                }),
                Err(e) => state.supdate(|s| {
                    if s.data.is_some() {
                        s.stale = Some(e.message);
                    } else {
                        s.error = Some(e.message);
                    }
                    s.loading = false;
                }),
            }
        });
    });
    Load { state, tick }
}
/// Loading, error or the data: `view! { {render(load, |d| view!{...})} }`.
pub fn render<T: Clone + Send + Sync + 'static>(
    l: Load<T>,
    f: impl Fn(T) -> AnyView + Send + Sync + 'static,
) -> impl IntoView {
    move || {
        let s = l.state.get();
        match (s.data, s.error) {
            (Some(d), _) => view! {
                {s.stale.map(|_| view! { <div class="ss-banner ss-warn" role="status"><p>"Not refreshed just now, so this may be out of date."</p><button type="button" class="ss-btn ss-btn-sm" on:click=move |_| l.reload()>"Try again"</button></div> })}
                {f(d)}
            }.into_any(),
            (None, Some(e)) => view! { <Failed error=e retry=l.reloader() /> }.into_any(),
            _ => view! { <Loading /> }.into_any(),
        }
    }
}

// ── Notes: what just happened, at the bottom of the screen, on whatever page you are by then ──
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Ok,
    Info,
    Tx,
    Warn,
    Bad,
}
impl Tone {
    // a note is the same dark bar whatever happened; the drawing beside the words says which kind
    fn icon(self) -> Option<&'static str> {
        match self {
            Tone::Ok => Some("check"),
            Tone::Tx => Some("digital"),
            Tone::Warn | Tone::Bad => Some("warning"),
            Tone::Info => None,
        }
    }
}
pub type UndoFn = Rc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<String, String>>>>>;
#[derive(Clone)]
struct NoteItem {
    id: u32,
    text: String,
    tone: Tone,
    undo: Option<UndoFn>,
}
pub struct Ask {
    pub title: String,
    pub body: Option<String>,
    pub action: Option<String>,
    pub danger: bool,
}
struct Question {
    ask: Ask,
    done: Rc<dyn Fn(bool)>,
}
thread_local! {
    static NOTES: RefCell<Option<RwSignal<Vec<NoteItem>, LocalStorage>>> = const { RefCell::new(None) };
    static ASKING: RefCell<Option<RwSignal<Option<Rc<Question>>, LocalStorage>>> = const { RefCell::new(None) };
    static NOTE_ID: RefCell<u32> = const { RefCell::new(0) };
}
/// Creates the toast and question signals on the app's root owner (called once from main), so no page that happens to speak
/// first owns them: a signal owned by a page is disposed with it, and the next `say` would panic.
pub fn init() {
    let _ = notes();
    let _ = asking();
}
fn notes() -> RwSignal<Vec<NoteItem>, LocalStorage> {
    NOTES.with(|n| {
        *n.borrow_mut()
            .get_or_insert_with(|| RwSignal::new_local(vec![]))
    })
}
fn asking() -> RwSignal<Option<Rc<Question>>, LocalStorage> {
    ASKING.with(|n| {
        *n.borrow_mut()
            .get_or_insert_with(|| RwSignal::new_local(None))
    })
}
fn drop_note(id: u32) {
    notes().update(|l| l.retain(|x| x.id != id));
}

/// Say what happened. It goes by itself after a few seconds (longer for a problem, or with an Undo).
pub fn say(text: impl Into<String>, tone: Tone) {
    say_undo(text, tone, None)
}
pub fn say_undo(text: impl Into<String>, tone: Tone, undo: Option<UndoFn>) {
    let text: String = text.into();
    if text.is_empty() {
        return;
    }
    let id = NOTE_ID.with(|i| {
        let mut i = i.borrow_mut();
        *i += 1;
        *i
    });
    let ms: u32 = if undo.is_some() {
        12_000
    } else {
        match tone {
            Tone::Bad => 15_000,
            Tone::Warn => 9_000,
            _ => 5_000,
        }
    };
    let extra = (text.chars().count().saturating_sub(80) * 40) as u32;
    notes().update(|l| {
        l.retain(|x| x.text != text);
        l.push(NoteItem {
            id,
            text,
            tone,
            undo,
        });
        let n = l.len();
        if n > 4 {
            l.drain(0..n - 4);
        }
    });
    after(ms + extra, move || drop_note(id));
}
/// Ask one question with two buttons; resolves true when the operator goes ahead.
pub async fn confirm(ask: Ask) -> bool {
    if let Some(q) = asking().get_untracked() {
        (q.done)(false);
    }
    let (tx, rx) = futures::channel::oneshot::channel::<bool>();
    let tx = Rc::new(RefCell::new(Some(tx)));
    let q = Rc::new_cyclic(|_| Question {
        ask,
        done: Rc::new(move |yes| {
            if let Some(t) = tx.borrow_mut().take() {
                let _ = t.send(yes);
            }
        }),
    });
    let mine = q.clone();
    asking().sset(Some(q));
    let r = rx.await.unwrap_or(false);
    if asking()
        .try_get_untracked()
        .flatten()
        .map_or(false, |c| Rc::ptr_eq(&c, &mine))
    {
        asking().sset(None);
    }
    r
}

/// Mounted once, in the shell.
#[component]
pub fn Notes() -> impl IntoView {
    let list = notes();
    view! {
        <div class="ss-notes" aria-live="polite">
            {move || list.get().into_iter().map(|x: NoteItem| {
                let id = x.id;
                let undo = x.undo.clone();
                view! { <div class="ss-note" role=(x.tone == Tone::Bad).then_some("alert")>
                    {x.tone.icon().map(|i| view! { <Icon name=i /> })}
                    <span>{x.text.clone()}</span>
                    {undo.map(|u| view! { <button type="button" on:click=move |_| { drop_note(id); let u = u.clone(); spawn_local(async move { match u().await { Ok(t) => say(if t.is_empty() { "Undone.".to_string() } else { t }, Tone::Ok), Err(e) => say(format!("Undo failed: {e}"), Tone::Bad) } }); }>"Undo"</button> })}
                </div> }
            }).collect_view()}
        </div>
        {move || asking().get().map(|q| view! { <QuestionDialog q=q /> })}
    }
}

#[component]
fn QuestionDialog(q: Rc<Question>) -> impl IntoView {
    let dlg = NodeRef::<leptos::html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(d) = dlg.get() {
            let _ = d.show_modal();
        }
    });
    let (title, body, action, danger) = (
        q.ask.title.clone(),
        q.ask.body.clone(),
        q.ask.action.clone().unwrap_or_else(|| "OK".into()),
        q.ask.danger,
    );
    let (d1, d2, d3) = (q.done.clone(), q.done.clone(), q.done.clone());
    view! {
        <dialog node_ref=dlg class="ss-dialog" aria-labelledby="ask-title" on:close=move |_| d1(false) on:keydown=|e| e.stop_propagation()>
            <h2 id="ask-title">{title}</h2>
            {body.map(|b| view! { <p style="font-size: 14px; line-height: 1.45">{b}</p> })}
            <div class="ss-dialog-actions">
                <button type="button" class="ss-btn" autofocus on:click=move |_| { if let Some(d) = dlg.get() { d.close(); } }>"Cancel"</button>
                <button type="button" class=if danger { "ss-btn ss-btn-delete" } else { "ss-btn ss-btn-primary" } on:click=move |_| { d2(true); if let Some(d) = dlg.get() { d.close(); } }>{action}</button>
            </div>
        </dialog>
    }
}
pub fn ask(title: &str, action: &str, danger: bool) -> Ask {
    Ask {
        title: title.into(),
        body: None,
        action: Some(action.into()),
        danger,
    }
}

/// use_load that refetches every `ms` (spots: 30 s).
pub fn use_poll<T, Fut>(f: impl Fn() -> Fut + 'static, ms: u32) -> Load<T>
where
    T: Clone + Send + Sync + 'static,
    Fut: Future<Output = ApiResult<T>> + 'static,
{
    let l = use_load(f);
    every(ms, move || l.reload());
    l
}
/// The chosen value of a <select> or <option> list: (value, label) pairs.
pub fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}
pub fn ask_body(title: &str, body: &str, action: &str, danger: bool) -> Ask {
    Ask {
        title: title.into(),
        body: Some(body.into()),
        action: Some(action.into()),
        danger,
    }
}
