// Which actions always ask, on a trusted site too (doc/browser-control-spec.md
// § Permission and safety) — decided here, for every way of acting. No Chrome
// API in this file, so ui/tests/browserFloor.test.mts can run it.

const FLOOR = [
  ["payment", ["pay", "buy", "purchase", "checkout", "place order", "order now", "subscribe", "add card", "billing"],
    ["支付", "付款", "付费", "购买", "購買", "下单", "下單", "提交订单", "提交訂單", "结算", "結算", "结账", "結帳", "订阅", "訂閱", "充值", "转账", "轉帳"]],
  ["security", ["password", "passkey", "two-factor", "2fa", "security key"],
    ["密码", "密碼", "验证码", "驗證碼", "通行密钥"]],
  ["destructive", ["delete", "remove", "deactivate", "erase", "uninstall"],
    ["删除", "刪除", "移除", "注销", "註銷", "清空", "卸载", "解除安裝"]],
  ["posting", ["post", "tweet", "send", "reply", "publish", "share"],
    ["发布", "發佈", "發布", "发表", "發表", "发送", "發送", "发帖", "发推", "回复", "回覆", "评论", "分享", "转发"]],
];

/// Whole-word / whole-phrase match on the target's accessible name:
/// "Post" trips the floor, "Postpone" doesn't. Chinese has no spaces between
/// words, so its words match anywhere in the name.
export function hardFloorCategory(name) {
  const text = String(name || "").toLowerCase();
  const words = text.split(/[^a-z0-9]+/).filter(Boolean);
  for (const [category, needles, chinese] of FLOOR) {
    if (chinese.some((w) => text.includes(w))) return category;
    for (const needle of needles) {
      const nw = needle.split(/[ -]/);
      for (let i = 0; i + nw.length <= words.length; i++) {
        if (nw.every((w, j) => words[i + j] === w)) return category;
      }
    }
  }
  return null;
}

/// Runs in the page (its source is sent there): what stands at the point, or
/// what has the focus when no point is given. `{name, submits, secret, writes}`,
/// or null when this page cannot see into it (another site's frame).
export function probeTarget(point) {
  let el = point ? document.elementFromPoint(point.x, point.y) : document.activeElement;
  for (;;) {
    const root = el && el.shadowRoot;
    const inner = root && (point ? root.elementFromPoint(point.x, point.y) : root.activeElement);
    if (!inner || inner === el) break;
    el = inner;
  }
  if (!el) return { name: "" };
  if (/^(IFRAME|FRAME|OBJECT|EMBED)$/.test(el.tagName)) return null;
  const CONTROL = "button,a,input,select,textarea,label,summary,[role=button],[role=link],[role=menuitem],[role=tab],[role=option]" +
    ",[contenteditable=''],[contenteditable=true],[contenteditable=plaintext-only],[onclick]";
  // A block of the page is not named by the whole text under it.
  const textOf = (e) => (e.matches(CONTROL) || e.textContent.length <= 80 ? e.textContent : "");
  const nameOf = (e) => {
    const ids = (e.getAttribute("aria-labelledby") || "").split(/\s+/).filter(Boolean);
    const labels = [...ids.map((id) => document.getElementById(id)), ...(e.labels || [])];
    const field = /^(INPUT|TEXTAREA|SELECT)$/.test(e.tagName) || e.isContentEditable;
    const pressed = e.tagName === "INPUT" && /^(submit|button|reset)$/.test(e.type) ? e.value : "";
    return [
      e.getAttribute("aria-label"), ...labels.map((l) => l && l.textContent), e.getAttribute("title"),
      e.getAttribute("alt"), e.getAttribute("placeholder"), pressed, field ? "" : textOf(e),
    ].filter(Boolean).join(" ").replace(/\s+/g, " ").trim().slice(0, 200);
  };
  let control = null;
  for (let e = el; e && !control; e = e.getRootNode().host) control = e.closest(CONTROL);
  control ||= el === document.body || el === document.documentElement ? null : el;
  if (!control) return { name: "" };
  const form = control.form || control.closest("form");
  const buttons = form ? [...form.querySelectorAll("button,input[type=submit],input[type=image]")] : [];
  const submit = buttons.find((b) => b.type === "submit" || b.type === "image");
  return {
    name: nameOf(control),
    submits: submit ? nameOf(submit) : "",
    secret: control.type === "password" || /password|one-time-code|cc-/.test(control.autocomplete || ""),
    writes: control.tagName === "TEXTAREA" || control.isContentEditable === true,
  };
}

/// The category that makes one action ask again, or null. `found` is
/// [`probeTarget`]'s answer (null: could not be seen), `ref` the name the
/// agent's own reading of the page gave the target, `keys` the chord of a key press.
export function floorFor({ op, found, ref = "", keys = "" }) {
  const named = hardFloorCategory(ref);
  if (named) return named;
  const key = keys.split("+").pop().trim().toLowerCase();
  // A letter, an arrow or Tab presses nothing by itself.
  const presses = op === "click" || key === "enter" || key === "space";
  if (op === "key" && !presses) return null;
  if (!found) return "unclear";
  if (found.secret && op === "type") return "security";
  const here = hardFloorCategory(found.name);
  if (here) return here;
  if (op !== "key" || key !== "enter") return null;
  // Enter in a form presses its button; where one writes, it sends in many places.
  if (found.secret) return "security";
  return hardFloorCategory(found.submits) || (found.writes ? "posting" : null);
}
