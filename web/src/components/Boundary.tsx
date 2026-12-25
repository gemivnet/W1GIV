// A page that fails to draw must not take the rest of the app with it, least of all Halt TX.
import { Component, type ReactNode } from 'react';
import { wsjtxApi } from '../api/wsjtx';

export class Boundary extends Component<{ name: string; children: ReactNode }, { error: Error | null; said: string }> {
  state = { error: null as Error | null, said: '' };
  static getDerivedStateFromError(error: Error) { return { error }; }
  componentDidUpdate(p: { name: string }) { if (p.name !== this.props.name && this.state.error) this.setState({ error: null, said: '' }); }
  render() {
    const { error, said } = this.state;
    if (!error) return this.props.children;
    const halt = () => wsjtxApi.halt('').then(() => this.setState({ said: 'Halt TX sent to WSJT-X.' }), (e: Error) => this.setState({ said: `Halt TX did not go through (${e.message}). Stop it in WSJT-X or at the radio.` }));
    return (
      <div className="ss-panel" role="alert" style={{ padding: 18, display: 'flex', flexDirection: 'column', gap: 12 }}>
        <h1 style={{ fontSize: 20 }}>This page could not be shown</h1>
        <div className="ss-muted" style={{ fontSize: 13 }}>{error.message}</div>
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
          <button className="ss-btn ss-btn-danger" onClick={() => void halt()}>Halt TX</button>
          <button className="ss-btn" onClick={() => location.reload()}>Reload</button>
        </div>
        {said && <div role="status" style={{ fontSize: 13 }}>{said}</div>}
      </div>
    );
  }
}
