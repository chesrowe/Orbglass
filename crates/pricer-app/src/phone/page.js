// The phone page: asks the PC for what to show (/api/view) and draws it.
// Every word comes ready made from the app (pricer_core::phone), so this
// file only lays them out, and the rules stay in tested Rust.
//
// Item names are written by the game and by strangers' listings: everything
// is put in as text (textContent), never as HTML.
"use strict";

const $ = (id) => document.getElementById(id);
let view = null;   // the last answer
let signingIn = false; // the code's form is shown: nothing draws over it
let failed = "";   // why there is none newer
let busy = false;
let seen = "";     // when the last answer came, on the phone's clock

/** An element: el("p.note", "words" | child | [children]). */
function el(kind, ...inside) {
  const [tag, ...classes] = kind.split(".");
  const e = document.createElement(tag);
  e.className = classes.join(" ");
  e.append(...inside.flat().filter((x) => x !== null && x !== undefined && x !== ""));
  return e;
}
const art = (name, cls) => {
  const e = el("img." + cls);
  e.src = `/art/${name}.png`;
  e.alt = "";
  // No game on that PC: no picture, and no broken one either.
  e.onerror = () => (e.style.visibility = "hidden");
  return e;
};
const row = (a, b, cls = "") => el("div.row", el("span" + cls, a), el("span", b));

async function ask(path, body) {
  const answer = await fetch(path, body === undefined ? {} : {
    method: "POST",
    // The app takes a POST only with this type: another site's form can't send it.
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (answer.status === 401 && path !== "/api/sign-in") { view = null; throw { signIn: true }; }
  const said = await answer.json();
  if (!answer.ok) throw new Error(said.error);
  return said;
}

function take(answer) {
  view = answer;
  signingIn = false;
  failed = "";
  seen = new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

async function look() {
  if (busy) return;
  busy = true;
  try {
    take(await ask("/api/view"));
  } catch (e) {
    if (e.signIn) { busy = false; return signIn(); }
    failed = view
      ? `Your PC didn't answer. This is from ${seen}.`
      : "Your PC didn't answer. Is it on, with the app running?";
  }
  busy = false;
  draw();
}

/** A press that changes something: sends it, then shows how things stand. */
async function press(what) {
  try {
    take(await ask("/api/do", what));
    // What was asked for takes a moment: look again soon, not in half a minute.
    setTimeout(look, 6000);
  } catch (e) {
    if (e.signIn) return signIn();
    failed = e.message || "Your PC didn't answer.";
  }
  draw();
}
function act(words, what, go) {
  const b = el("button.act" + (document.body.classList.contains("plain") ? "" : ".art") + (go ? ".go" : ""), words);
  b.onclick = () => { b.disabled = true; press(what); };
  return b;
}

const screens = {
  search: { title: "Long search", draw: searches },
  shop: { title: "My shop", draw: shop },
  upgrades: { title: "Upgrades", draw: (v) => finds(v.upgrades) },
  flips: { title: "Flips", draw: (v) => finds(v.flips) },
};

function home(v) {
  return v.cards.map((c) => {
    const b = el("button.card" + (c.new ? ".new" : ""),
      art(c.picture, "lead"),
      el("span",
        el("div.name", c.name, c.new ? el("span.badge", String(c.new)) : ""),
        el("div.say", c.say),
        el("div.more", c.more)));
    b.onclick = () => (location.hash = c.id);
    return b;
  });
}

function searches(v) {
  if (!v.searches.length) return [el("p.note", "No long search yet. Start one in the app's Upgrades window.")];
  return v.searches.flatMap((s) => [
    el("section.card",
      row(s.name, el("span" + (s.ok ? ".good" : ".bad"), s.state), ".name"),
      el("p.more", s.goal),
      s.gain ? el("p.big", s.gain) : "",
      el("p.more", s.gain ? "over your build, best so far" : "Nothing better found yet"),
      s.trouble ? el("p.bad", s.trouble) : "",
      row("Searching for", s.time), row("Last new best", s.last), s.step ? el("p.more", s.step) : "",
      s.can.length ? el("div.acts", s.can.map((c) => act(c.words, { do: c.do, id: s.id }, c.do === "continue" || c.do === "resume"))) : ""),
    s.finds.length ? el("h2", "Best finds") : "",
    s.finds.length ? el("section.card.list", s.finds.map((f) =>
      el("div", row(f.gain, f.kind, ".good"), el("ul", f.items.map((i) => el("li", i)))))) : "",
  ]).filter(Boolean);
}

function shop(v) {
  const s = v.shop;
  return [
    ...s.gone.map((g) => el("section.card.new",
      el("p.name", "Did this sell?"), row(g.title, g.ask, "." + g.rarity), el("p.more", g.when),
      el("div.acts", act("Yes, sold", { do: "sold", id: g.id }, true), act("No", { do: "not-sold", id: g.id })))),
    el("h2", "For sale"),
    s.items.length ? el("section.card.list", s.items.map((i) => el("div",
      row(i.title, i.ask, "." + i.rarity), row(el("span" + i.mood, i.verdict), i.up)))) : el("p.note", s.none),
    s.sales.length ? el("h2", "Sold") : "",
    s.sales.length ? el("section.card.list", s.sales.map((i) => el("div", row(i.title, i.ask), el("p.more", i.when)))) : "",
    el("p.note", s.read),
  ].filter(Boolean);
}

function finds(w) {
  return [
    el("p.note", w.say),
    ...w.finds.map((f) => el("section.card" + (f.new ? ".new" : ""),
      f.over ? el("p.more", f.over) : "",
      row(f.title, f.price, ".name." + f.rarity),
      el("p.good", f.gain), el("p.more", f.more), el("p.more", f.when))),
  ];
}

function draw() {
  $("trouble").hidden = !failed;
  $("trouble").textContent = failed;
  const at = location.hash.slice(1);
  const screen = screens[at];
  $("back").hidden = !screen || !view;
  // Also when the very first look failed: it is all there is to press then.
  $("again").hidden = signingIn;
  $("title").textContent = screen && view ? screen.title : "My PC";
  $("main").replaceChildren(...(view ? (screen ? screen.draw(view) : home(view)) : []));
}

function signIn() {
  view = null;
  signingIn = true;
  failed = "";
  draw();
  const box = el("input");
  box.autocomplete = "one-time-code";
  box.maxLength = 12;
  box.setAttribute("aria-label", "Code");
  // The address in the PC's square picture brings the code along, after the
  // `#`, which a browser never sends. Taken out of the address at once, or
  // it would stay in the phone's history.
  const brought = location.hash.match(/^#code=([A-Z0-9-]+)$/);
  if (brought) {
    history.replaceState(null, "", "/");
    box.value = brought[1];
  }
  const go = act("Sign in", {}, true);
  go.onclick = null;
  const form = el("form", el("p", "In the app on your PC, open Settings > Phone page and press “Add a phone”. Scan the square it shows with this phone's camera, or type the code under it:"), box, go);
  form.onsubmit = async (e) => {
    e.preventDefault();
    go.disabled = true;
    try {
      await ask("/api/sign-in", { code: box.value });
      look();
    } catch (e) {
      go.disabled = false;
      failed = e.message || "Your PC didn't answer.";
      $("trouble").hidden = false;
      $("trouble").textContent = failed;
    }
  };
  $("main").replaceChildren(form);
  if (brought) form.requestSubmit();
}

$("back").onclick = () => (location.hash = "");
// On the shop's screen "again" has the PC read the shop; elsewhere the
// newest is a moment old anyway.
$("again").onclick = () => (view && location.hash === "#shop" ? press({ do: "read-shop" }) : look());
onhashchange = () => { if (view) { draw(); scrollTo(0, 0); } };
// Whether the PC has the game's pictures, before the first drawing.
const probe = new Image();
probe.onload = look;
probe.onerror = () => { document.body.classList.add("plain"); look(); };
probe.src = "/art/button.normal.left.png";
// Kept up to date while it is looked at, and on coming back to it. Also with
// nothing to show yet: the PC may have been asleep when the page was opened.
setInterval(() => { if (!document.hidden && !signingIn) look(); }, 30000);
document.addEventListener("visibilitychange", () => { if (!document.hidden && !signingIn) look(); });
