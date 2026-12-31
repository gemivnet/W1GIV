//! Part 97: the amateur service rules (47 CFR Part 97) from the eCFR, cached by the server (web/src/screens/Rules.tsx).
use crate::{
    api::part97::{self, Block, Hit, Part97List},
    router::{A, query_state},
    ui::*,
    util::*,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::sync::Arc;

const ITALIC_ON: char = '\u{E000}';
const ITALIC_OFF: char = '\u{E001}';
const APPENDIX: &str = "Appendix 1 to Part 97";

fn num_part(n: &str) -> &str {
    n.split('-').next().unwrap_or(n)
}
fn key(n: &str) -> i64 {
    num_part(n).replace("97.", "").parse().unwrap_or(0)
}
fn title(num: &str) -> String {
    if num.chars().next().map_or(false, |c| c.is_ascii_digit()) {
        format!("{} {num}", if num.contains('-') { "§§" } else { "§" })
    } else {
        num.to_string()
    }
}

/// Which section a mention like "97.303" belongs to (a reserved range holds its numbers too), or None.
#[derive(Clone, PartialEq)]
struct Resolver(Arc<Vec<String>>);
impl Resolver {
    fn new(list: Option<&Part97List>) -> Self {
        Self(Arc::new(
            list.map(|l| {
                l.subparts
                    .iter()
                    .flat_map(|s| s.sections.iter().map(|x| x.num.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        ))
    }
    fn resolve(&self, r: &str) -> Option<String> {
        if r.to_lowercase().starts_with("appendix") {
            return self
                .0
                .iter()
                .any(|n| n == APPENDIX)
                .then(|| APPENDIX.to_string());
        }
        if self.0.iter().any(|n| n == r) {
            return Some(r.to_string());
        }
        let k = key(r);
        self.0
            .iter()
            .find(|n| {
                n.contains('-')
                    && k >= key(n)
                    && k <= n
                        .split('-')
                        .nth(1)
                        .map_or(0, |e| e.replace("97.", "").parse().unwrap_or(0))
            })
            .cloned()
    }
}

/// Finds "97.nnn" (not inside a longer number) and "Appendix 1 to (this) part 97" in `s`: (start, end).
fn refs(s: &str) -> Vec<(usize, usize)> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    // byte for byte as long as `s`: its places are cut out of `s`
    let lower = s.to_ascii_lowercase();
    while i < b.len() {
        if b[i] == b'9'
            && s[i..].starts_with("97.")
            && (i == 0 || !(b[i - 1].is_ascii_digit() || b[i - 1] == b'.'))
        {
            let mut j = i + 3;
            let mut d = 0;
            while j < b.len() && b[j].is_ascii_digit() && d < 3 {
                j += 1;
                d += 1;
            }
            if d >= 1 && !(j < b.len() && b[j].is_ascii_digit()) {
                out.push((i, j));
                i = j;
                continue;
            }
        }
        if (b[i] == b'A' || b[i] == b'a')
            && lower.is_char_boundary(i)
            && lower
                .get(i..)
                .map_or(false, |r| r.starts_with("appendix 1 to "))
        {
            let rest = &lower[i + 14..];
            let add = if rest.starts_with("this part 97") {
                Some(14 + 12)
            } else if rest.starts_with("part 97") {
                Some(14 + 7)
            } else {
                None
            };
            if let Some(a) = add {
                out.push((i, i + a));
                i += a;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Text with italics and links to the sections it mentions.
#[component]
fn Text(text: String, resolve: Resolver) -> impl IntoView {
    let mut out: Vec<AnyView> = vec![];
    let mut italic = false;
    let mut buf = String::new();
    let mut parts: Vec<(bool, String)> = vec![];
    for c in text.chars() {
        if c == ITALIC_ON || c == ITALIC_OFF {
            if !buf.is_empty() {
                parts.push((italic, std::mem::take(&mut buf)));
            }
            italic = c == ITALIC_ON;
        } else {
            buf.push(c);
        }
    }
    if !buf.is_empty() {
        parts.push((italic, buf));
    }
    for (it, part) in parts {
        let mut bits: Vec<AnyView> = vec![];
        let mut at = 0;
        for (a, b) in refs(&part) {
            let m = part[a..b].to_string();
            let Some(to) = resolve.resolve(&m) else {
                continue;
            };
            bits.push(part[at..a].to_string().into_any());
            bits.push(view! { <A to=format!("/rules?s={}", enc(&to))>{m.clone()}</A> }.into_any());
            at = b;
        }
        bits.push(part[at..].to_string().into_any());
        out.push(if it {
            view! { <em>{bits}</em> }.into_any()
        } else {
            bits.into_any()
        });
    }
    out
}

fn when(iso: &str) -> String {
    let d = js_sys::Date::new(&iso.into());
    if d.get_time().is_nan() {
        return iso.to_string();
    }
    String::from(d.to_locale_string("en-US", &js_sys::Object::new()))
}
fn when_nice(iso: &str) -> String {
    let d = js_sys::Date::new(&iso.into());
    if d.get_time().is_nan() {
        return iso.to_string();
    }
    let o = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&o, &"dateStyle".into(), &"medium".into());
    let _ = js_sys::Reflect::set(&o, &"timeStyle".into(), &"short".into());
    String::from(d.to_locale_string("en-US", &o))
}

#[derive(Clone)]
enum Hits {
    None,
    Found(String, Vec<Hit>),
    Err(String, String),
}

#[component]
pub fn Rules() -> impl IntoView {
    let narrow = use_narrow();
    let (s, _) = query_state("s", "");
    let (q, set_q) = query_state("q", "");
    let list = use_load(|| part97::list());
    let resolve = Memo::new(move |_| Resolver::new(list.state.get().data.as_ref()));
    let first = move || {
        list.state
            .get()
            .data
            .and_then(|d| {
                d.subparts
                    .iter()
                    .flat_map(|p| p.sections.iter())
                    .find(|x| !x.reserved)
                    .map(|x| x.num.clone())
            })
            .unwrap_or_default()
    };
    let num = Memo::new(move |_| {
        let s = s.get();
        if s.is_empty() { first() } else { s }
    });
    let section = use_load(move || {
        let n = num.get();
        let _ = list.state.get().data.map(|d| d.fetched_at);
        async move {
            if n.is_empty() {
                Ok(None)
            } else {
                part97::section(&n).await.map(Some)
            }
        }
    });
    let hits = RwSignal::new(Hits::None);
    let term = Memo::new(move |_| q.get().trim().to_string());
    let seq = std::rc::Rc::new(std::cell::Cell::new(0u32));
    Effect::new(move |_| {
        let t = term.get();
        let g = seq.get() + 1;
        seq.set(g);
        if t.chars().count() < 2 {
            hits.set(Hits::None);
            return;
        }
        let seq = seq.clone();
        spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(200).await;
            if seq.get() != g {
                return;
            }
            let r = part97::search(&t).await;
            if seq.get() != g {
                return;
            }
            hits.sset(match r {
                Ok(h) => Hits::Found(t, h),
                Err(e) => Hits::Err(t, e.message),
            });
        });
    });
    let empty = move || {
        list.state
            .get()
            .data
            .map_or(false, |d| d.subparts.is_empty())
    };

    let left_style = move || {
        format!(
            "padding: 12px; display: flex; flex-direction: column; gap: 10px;{}",
            if narrow.get() {
                ""
            } else {
                " position: sticky; top: 12px; max-height: calc(100vh - 24px)"
            }
        )
    };
    let left = view! {
        <section class="ss-panel" aria-label="Sections" style=left_style>
            <input class="ss-input" style="flex-shrink: 0" type="search" placeholder="Search the rules" aria-label="Search Part 97" prop:value=move || q.get() on:input=move |e| set_q.run(value_of(&e)) />
            <div style=move || format!("overflow-y: auto; display: flex; flex-direction: column; gap: 12px;{}", if narrow.get() { " max-height: 280px" } else { "" })>
                {move || {
                    let t = term.get();
                    if t.chars().count() >= 2 {
                        match hits.get() {
                            Hits::Found(ht, h) if ht == t => if h.is_empty() { view! { <div class="ss-empty">"No section mentions \""{t.clone()}"\"."</div> }.into_any() } else {
                                let cnt = h.len();
                                view! {
                                    <div class="ss-label">{cnt}" "{if cnt == 1 { "section" } else { "sections" }}</div>
                                    {h.into_iter().map(|h| { let (n1, n2) = (h.num.clone(), h.num.clone()); let tt = t.clone(); view! {
                                        <A to=format!("/rules?s={}&q={}", enc(&h.num), enc(&tt)) attr:aria-current=(h.num == num.get()).then_some("true") style=format!("text-decoration: none; color: var(--ink); display: block; padding: 6px 8px; border-radius: var(--radius-md); background: {}", if n1 == num.get_untracked() { "var(--accent-soft)" } else { "transparent" })>
                                            <div style="font-size: 13px; font-weight: 600"><span class="m">{title(&n2)}</span>" "{h.heading.clone()}</div>
                                            {(!h.snippet.is_empty()).then(|| view! { <div style="font-size: 12px; color: var(--muted); margin-top: 2px">{h.snippet.clone()}</div> })}
                                        </A> } }).collect_view()}
                                }.into_any()
                            },
                            Hits::Err(et, e) if et == t => view! { <div class="ss-empty" role="alert">"Search failed: "{e}</div> }.into_any(),
                            _ => view! { <div class="ss-empty">"Searching…"</div> }.into_any(),
                        }
                    } else {
                        let st = list.state.get();
                        match (st.data, st.error) {
                            (None, Some(e)) => view! { <Failed error=e retry=list.reloader() /> }.into_any(),
                            (None, None) => view! { <Loading /> }.into_any(),
                            (Some(d), _) if d.subparts.is_empty() => view! { <div class="ss-empty">"No copy of Part 97 yet."</div> }.into_any(),
                            (Some(d), _) => { let cur = num.get(); d.subparts.into_iter().map(|p| view! {
                                <div>
                                    <div class="ss-label" style="margin-bottom: 4px">{if p.id == "Appendix" { "Appendix".to_string() } else { format!("Subpart {}", p.id) }}": "{p.title.to_string()}</div>
                                    {p.sections.into_iter().map(|x| { let on = x.num == cur; let app = x.num.starts_with("Appendix"); view! {
                                        <A to=format!("/rules?s={}", enc(&x.num)) attr:aria-current=on.then_some("true") style=format!("display: flex; gap: 8px; padding: 4px 8px; border-radius: var(--radius-md); text-decoration: none; font-size: 13px; color: {}; font-weight: {}; background: {}", if x.reserved { "var(--muted)" } else { "var(--ink)" }, if on { 600 } else { 400 }, if on { "var(--accent-soft)" } else { "transparent" })>
                                            <span class="m" style=format!("flex: none; min-width: {}px", if app { 0 } else { 52 })>{if app { "App. 1".to_string() } else { x.num.clone() }}</span>
                                            <span>{x.heading.trim_end_matches('.').to_string()}</span>
                                        </A> } }).collect_view()}
                                </div> }).collect_view().into_any() }
                        }
                    }
                }}
            </div>
        </section>
    };

    let right = view! {
        <section class="ss-panel" aria-label="Section text" style="padding: 18px 22px; display: flex; flex-direction: column; gap: 12px; min-width: 0">
            {move || {
                let d = list.state.get().data;
                let sec_state = section.state.get();
                let n = num.get();
                if empty() {
                    let e = d.as_ref().and_then(|d| d.error.clone()).map(|e| format!("The server could not fetch Part 97 from the eCFR: {e}. ")).unwrap_or_default();
                    return view! { <div class="ss-empty">{e}"It fetches the rules from the eCFR when it starts and once a week, and shows them here."</div> }.into_any();
                }
                let body: AnyView = if n.is_empty() || (sec_state.data.is_none() && sec_state.error.is_none()) { view! { <Loading /> }.into_any() }
                else if let Some(e) = sec_state.error.clone().filter(|_| sec_state.data.is_none()) {
                    if e.to_lowercase().starts_with("no section") { view! { <div class="ss-empty">{e}"."</div> }.into_any() } else { view! { <Failed error=e retry=section.reloader() /> }.into_any() }
                } else if let Some(Some(sec)) = sec_state.data {
                    let res = resolve.get();
                    let chip = if sec.subpart.id == "Appendix" { format!("Appendix: {}", sec.subpart.title) } else { format!("Subpart {}: {}", sec.subpart.id, sec.subpart.title) };
                    view! {
                        <div style="display: flex; align-items: baseline; gap: 10px; flex-wrap: wrap">
                            <h2 style="font-size: 20px; font-weight: 700">{if sec.reserved { view! { {format!("{} {}", title(&sec.num), sec.heading)} }.into_any() } else { view! { <span class="m">{title(&sec.num)}</span>" "{sec.heading.clone()} }.into_any() }}</h2>
                            <span class="ss-tag">{chip}</span>
                            <div style="flex: 1"></div>
                            <a class="ss-btn" href=sec.ecfr_url.clone() target="_blank" rel="noreferrer">"View on ecfr.gov"</a>
                        </div>
                        {(!sec.note.trim().is_empty()).then(|| view! {
                            <aside role="note" aria-label="Station note" style="background: var(--info-soft); border-radius: var(--radius-lg); padding: 10px 14px; font-size: 14px; color: var(--ink)">
                                <div class="ss-label" style="color: var(--info-ink); margin-bottom: 3px">"For this station"</div>{sec.note.clone()}
                            </aside> })}
                        <div style="font-size: 14px; line-height: 1.55; color: var(--ink)">
                            {sec.blocks.iter().map(|b| match b {
                                Block::Table { head, rows } => view! {
                                    <div style="overflow-x: auto; border: 1px solid var(--line); border-radius: var(--radius-lg); margin: 6px 0 10px"><table class="ss-table" style="font-size: 13px">
                                        {(!head.is_empty()).then(|| view! { <thead>{head.iter().map(|r| view! { <tr>{r.iter().map(|c| view! { <th style="white-space: normal"><Text text=c.clone() resolve=res.clone() /></th> }).collect_view()}</tr> }).collect_view()}</thead> })}
                                        <tbody>{rows.iter().map(|r| view! { <tr>{r.iter().enumerate().map(|(j, c)| view! { <td class=(j > 0).then_some("m") style="white-space: normal"><Text text=c.clone() resolve=res.clone() /></td> }).collect_view()}</tr> }).collect_view()}</tbody>
                                    </table></div> }.into_any(),
                                Block::Note { text } => view! { <div class="ss-well" style="margin: 6px 0; font-size: 13px; color: var(--ink-2)"><Text text=text.clone() resolve=res.clone() /></div> }.into_any(),
                                Block::P { level, text } => view! { <p style=format!("margin: 0 0 8px; padding-left: {}px", level * 22)><Text text=text.clone() resolve=res.clone() /></p> }.into_any(),
                            }).collect_view()}
                        </div>
                        {(!sec.citation.is_empty()).then(|| view! { <div class="m" style="font-size: 12px; color: var(--muted); border-top: 1px solid var(--line); padding-top: 10px">{sec.citation.clone()}</div> })}
                    }.into_any()
                } else { ().into_any() };
                let foot = d.and_then(|d| d.as_of.clone().map(|a| (a, d.fetched_at.clone(), d.error.clone()))).map(|(a, f, e)| view! {
                    <div style="font-size: 12px; color: var(--muted)">
                        "Current as of "{a}" (eCFR), fetched "{f.map(|f| when_nice(&f)).unwrap_or_default()}"."
                        {e.map(|e| format!(" The last refresh failed ({e}), so this is the earlier copy."))}
                        " Text from the eCFR, which may lag the official Code of Federal Regulations and the Federal Register. The station notes are plain-language readings, not legal advice."
                    </div> });
                view! { {body}{foot} }.into_any()
            }}
        </section>
    };
    view! {
        <PageHeader title="Part 97" sub="The amateur service rules, 47 CFR Part 97" />
        <div style=move || format!("display: grid; grid-template-columns: {}; gap: 16px; align-items: start", if narrow.get() { "minmax(0,1fr)" } else { "340px minmax(0,1fr)" })>{left}{right}</div>
    }
}
