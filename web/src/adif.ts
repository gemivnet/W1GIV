// ADIF writer for exports made in the browser (byte lengths, like the backend's).
export function toAdif(records: Record<string, string>[]): string {
  const enc = new TextEncoder();
  const f = (k: string, v: string) => `<${k}:${enc.encode(v).length}>${v}`;
  const head = `Exported by W1GIV\n${f('ADIF_VER', '3.1.4')}\n${f('PROGRAMID', 'w1giv')}\n<EOH>\n`;
  return head + records.map((r) => Object.entries(r).filter(([, v]) => v !== '').map(([k, v]) => f(k, v)).join(' ') + ' <EOR>').join('\n') + '\n';
}

export function download(name: string, text: string) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}
