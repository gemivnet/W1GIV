// Part 97: the amateur service rules (47 CFR Part 97) from the eCFR, cached by the server (src/features/part97.ts).
// Left: search and the section list by subpart. Right: one section, with the station note above it when there is one.
// Deep link: /rules?s=97.221. References to other sections inside the text open that section here.
import { Fragment, useEffect, useMemo, useState, type ReactNode } from 'react';
import { useLoad } from '../api';
import { Link, useQueryState } from '../router';
import { Failed, Loading, PageHeader, useNarrow } from '../components/ui';
import { part97Api, type Block, type Part97List, type Part97Hit } from '../api/part97';

const ITALIC_ON = '';
const ITALIC_OFF = '';
const APPENDIX = 'Appendix 1 to Part 97';
const REF = /(?<![\d.])97\.\d{1,3}(?![\d])|[Aa]ppendix 1 to (?:this )?part 97/g;

const numPart = (n: string) => n.split('-')[0]!;
const key = (n: string) => Number(numPart(n).replace('97.', ''));
const title = (num: string) => (/^\d/.test(num) ? `${num.includes('-') ? '§§' : '§'} ${num}` : num);

/** Which section a mention like "97.303" belongs to (a reserved range holds its numbers too), or null. */
function resolver(list: Part97List | undefined) {
  const nums = (list?.subparts ?? []).flatMap((s) => s.sections.map((x) => x.num));
  return (ref: string): string | null => {
    if (/^appendix/i.test(ref)) return nums.includes(APPENDIX) ? APPENDIX : null;
    if (nums.includes(ref)) return ref;
    const k = key(ref);
    return nums.find((n) => n.includes('-') && k >= key(n) && k <= Number(n.split('-')[1]!.replace('97.', ''))) ?? null;
  };
}

/** Text with italics and links to the sections it mentions. */
function Text({ text, resolve }: { text: string; resolve: (ref: string) => string | null }) {
  const out: ReactNode[] = [];
  let italic = false;
  text.split(/([])/).forEach((part, i) => {
    if (part === ITALIC_ON) { italic = true; return; }
    if (part === ITALIC_OFF) { italic = false; return; }
    if (!part) return;
    const bits: ReactNode[] = [];
    let at = 0;
    for (const m of part.matchAll(REF)) {
      const to = resolve(m[0]);
      if (!to) continue;
      bits.push(part.slice(at, m.index));
      bits.push(<Link key={`${i}-${m.index}`} to={`/rules?s=${encodeURIComponent(to)}`}>{m[0]}</Link>);
      at = m.index + m[0].length;
    }
    bits.push(part.slice(at));
    out.push(italic ? <em key={i}>{bits}</em> : <Fragment key={i}>{bits}</Fragment>);
  });
  return <>{out}</>;
}

function Table({ b, resolve }: { b: Extract<Block, { k: 'table' }>; resolve: (ref: string) => string | null }) {
  return (
    <div style={{ overflowX: 'auto', border: '1px solid var(--line)', borderRadius: 'var(--radius-lg)', margin: '6px 0 10px' }}>
      <table className="ss-table" style={{ fontSize: 13 }}>
        {b.head.length > 0 && <thead>{b.head.map((r, i) => <tr key={i}>{r.map((c, j) => <th key={j} style={{ whiteSpace: 'normal' }}><Text text={c} resolve={resolve} /></th>)}</tr>)}</thead>}
        <tbody>{b.rows.map((r, i) => <tr key={i}>{r.map((c, j) => <td key={j} className={j ? 'm' : undefined} style={{ whiteSpace: 'normal' }}><Text text={c} resolve={resolve} /></td>)}</tr>)}</tbody>
      </table>
    </div>
  );
}

function when(iso: string | null) {
  if (!iso) return '';
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
}

export default function Rules() {
  const narrow = useNarrow();
  const [s] = useQueryState('s', '');
  const [q, setQ] = useQueryState('q', '');
  const list = useLoad(() => part97Api.list(), []);
  const resolve = useMemo(() => resolver(list.data), [list.data]);
  const first = list.data?.subparts.flatMap((p) => p.sections).find((x) => !x.reserved)?.num ?? '';
  const num = s || first;
  const section = useLoad(() => (num ? part97Api.section(num) : Promise.resolve(null)), [num, list.data?.fetchedAt]);

  const [hits, setHits] = useState<{ q: string; hits: Part97Hit[] } | { q: string; error: string } | null>(null);
  const term = q.trim();
  useEffect(() => {
    if (term.length < 2) { setHits(null); return; }
    let live = true;
    const t = setTimeout(() => part97Api.search(term).then((h) => live && setHits({ q: term, hits: h }), (e: Error) => live && setHits({ q: term, error: e.message })), 200);
    return () => { live = false; clearTimeout(t); };
  }, [term]);

  const d = list.data;
  const empty = !!d && d.subparts.length === 0;

  const left = (
    <section className="ss-panel" aria-label="Sections" style={{ padding: 12, display: 'flex', flexDirection: 'column', gap: 10, ...(narrow ? {} : { position: 'sticky', top: 12, maxHeight: 'calc(100vh - 24px)' }) }}>
      <input className="ss-input" style={{ flexShrink: 0 }} type="search" placeholder="Search the rules" aria-label="Search Part 97" value={q} onChange={(e) => setQ(e.target.value)} />
      <div style={{ overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 12, ...(narrow ? { maxHeight: 280 } : {}) }}>
        {term.length >= 2 ? (
          !hits || hits.q !== term ? <div className="ss-empty">Searching…</div>
            : 'error' in hits ? <div className="ss-empty" role="alert">Search failed: {hits.error}</div>
            : hits.hits.length === 0 ? <div className="ss-empty">No section mentions "{term}".</div>
            : (
              <>
                <div className="ss-label">{hits.hits.length} {hits.hits.length === 1 ? 'section' : 'sections'}</div>
                {hits.hits.map((h) => (
                  <Link key={h.num} to={`/rules?s=${encodeURIComponent(h.num)}&q=${encodeURIComponent(term)}`} aria-current={h.num === num ? 'true' : undefined}
                    style={{ textDecoration: 'none', color: 'var(--ink)', display: 'block', padding: '6px 8px', borderRadius: 'var(--radius-md)', background: h.num === num ? 'var(--accent-soft)' : 'transparent' }}>
                    <div style={{ fontSize: 13, fontWeight: 600 }}><span className="m">{title(h.num)}</span> {h.heading}</div>
                    {h.snippet && <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 2 }}>{h.snippet}</div>}
                  </Link>
                ))}
              </>
            )
        ) : list.loading && !d ? <Loading />
          : list.error ? <Failed error={list.error} retry={list.reload} />
          : empty ? <div className="ss-empty">No copy of Part 97 yet.</div>
          : d!.subparts.map((p) => (
            <div key={p.id}>
              <div className="ss-label" style={{ marginBottom: 4 }}>{p.id === 'Appendix' ? 'Appendix' : `Subpart ${p.id}`}: {p.title}</div>
              {p.sections.map((x) => (
                <Link key={x.num} to={`/rules?s=${encodeURIComponent(x.num)}`} aria-current={x.num === num ? 'true' : undefined}
                  style={{ display: 'flex', gap: 8, padding: '4px 8px', borderRadius: 'var(--radius-md)', textDecoration: 'none', fontSize: 13, color: x.reserved ? 'var(--muted)' : 'var(--ink)', fontWeight: x.num === num ? 600 : 400, background: x.num === num ? 'var(--accent-soft)' : 'transparent' }}>
                  <span className="m" style={{ flex: 'none', minWidth: x.num.startsWith('Appendix') ? 0 : 52 }}>{x.num.startsWith('Appendix') ? 'App. 1' : x.num}</span>
                  <span>{x.heading.replace(/\.$/, '')}</span>
                </Link>
              ))}
            </div>
          ))}
      </div>
    </section>
  );

  const sec = section.data;
  const right = (
    <section className="ss-panel" aria-label="Section text" style={{ padding: '18px 22px', display: 'flex', flexDirection: 'column', gap: 12, minWidth: 0 }}>
      {empty ? (
        <div className="ss-empty">
          {d?.error ? `The server could not fetch Part 97 from the eCFR: ${d.error}. ` : ''}It fetches the rules from the eCFR when it starts and once a week, and shows them here.
        </div>
      ) : !num || (section.loading && !sec) ? <Loading />
        : section.error ? (/^no section/.test(section.error) ? <div className="ss-empty">{section.error}.</div> : <Failed error={section.error} retry={section.reload} />)
        : !sec ? null : (
          <>
            <div style={{ display: 'flex', alignItems: 'baseline', gap: 10, flexWrap: 'wrap' }}>
              <h2 style={{ fontSize: 20, fontWeight: 700 }}>{sec.reserved ? `${title(sec.num)} ${sec.heading}` : <><span className="m">{title(sec.num)}</span> {sec.heading}</>}</h2>
              <span className="ss-tag">{sec.subpart.id === 'Appendix' ? 'Appendix' : `Subpart ${sec.subpart.id}`}: {sec.subpart.title}</span>
              <div style={{ flex: 1 }} />
              <a className="ss-btn" href={sec.ecfrUrl} target="_blank" rel="noreferrer">View on ecfr.gov</a>
            </div>
            {sec.note.trim() && (
              <aside role="note" aria-label="Station note" style={{ background: 'var(--info-soft)', borderRadius: 'var(--radius-lg)', padding: '10px 14px', fontSize: 14, color: 'var(--ink)' }}>
                <div className="ss-label" style={{ color: 'var(--info-ink)', marginBottom: 3 }}>For this station</div>
                {sec.note}
              </aside>
            )}
            <div style={{ fontSize: 14, lineHeight: 1.55, color: 'var(--ink)' }}>
              {sec.blocks.map((b, i) => b.k === 'table' ? <Table key={i} b={b} resolve={resolve} />
                : b.k === 'note' ? <div key={i} className="ss-well" style={{ padding: '8px 12px', margin: '6px 0', fontSize: 13, color: 'var(--ink-2)' }}><Text text={b.text} resolve={resolve} /></div>
                : <p key={i} style={{ margin: '0 0 8px', paddingLeft: b.level * 22 }}><Text text={b.text} resolve={resolve} /></p>)}
            </div>
            {sec.citation && <div className="m" style={{ fontSize: 12, color: 'var(--muted)', borderTop: '1px solid var(--line)', paddingTop: 10 }}>{sec.citation}</div>}
          </>
        )}
      {d && d.asOf && (
        <div style={{ fontSize: 12, color: 'var(--muted)' }}>
          Current as of {d.asOf} (eCFR), fetched {when(d.fetchedAt)}.
          {d.error && <> The last refresh failed ({d.error}), so this is the earlier copy.</>}
          {' '}Text from the eCFR, which may lag the official Code of Federal Regulations and the Federal Register. The station notes are plain-language readings, not legal advice.
        </div>
      )}
    </section>
  );

  return (
    <>
      <PageHeader title="Part 97" sub="The amateur service rules, 47 CFR Part 97" />
      <div style={{ display: 'grid', gridTemplateColumns: narrow ? 'minmax(0,1fr)' : '340px minmax(0,1fr)', gap: 16, alignItems: 'start' }}>
        {left}
        {right}
      </div>
    </>
  );
}
