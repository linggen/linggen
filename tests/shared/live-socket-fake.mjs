// Fake WebSocket shared by the dialect and page tests.
export function rig() {
  const events = [];
  const sent = [];
  const ws = {
    readyState: 0,
    send: data => sent.push(JSON.parse(data)),
    close() { this.readyState = 3; this.onclose?.({ code: 1000 }); },
    open() { this.readyState = 1; this.onopen(); },
    receive(frame) { this.onmessage?.({ data: typeof frame === 'object' && !ArrayBuffer.isView(frame) && !(frame instanceof ArrayBuffer) ? JSON.stringify(frame) : frame }); },
  };
  const r = { ws, sent, events, deps: { onEvent: e => events.push(e), openSocket: url => { r.url = new URL(url); return ws; } } };
  return r;
}
