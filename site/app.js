// Everything here is extra: the page reads and downloads fine without it.
const root = document.documentElement;
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;

/* ---------- language ---------- */
const toggle = document.querySelector("[data-toggle-lang]");
function setLanguage(lang) {
  root.lang = lang;
  toggle.textContent = lang === "vi" ? "English" : "Tiếng Việt";
}
let saved = null;
try { saved = localStorage.getItem("lang"); } catch { /* storage blocked */ }
setLanguage(saved === "vi" || saved === "en" ? saved : (navigator.language.startsWith("vi") ? "vi" : "en"));
toggle.hidden = false;
toggle.addEventListener("click", () => {
  setLanguage(root.lang === "vi" ? "en" : "vi");
  try { localStorage.setItem("lang", root.lang); } catch { /* storage blocked */ }
});

/* ---------- copy buttons ---------- */
if (navigator.clipboard) {
  for (const button of document.querySelectorAll("[data-copy]")) {
    button.hidden = false;
    button.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(button.dataset.copy);
      } catch {
        const range = document.createRange();
        range.selectNodeContents(button.parentElement.querySelector("code"));
        const selection = window.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
        return;
      }
      button.classList.add("copied");
      setTimeout(() => button.classList.remove("copied"), 1500);
    });
  }
}

/* ---------- Windows by default; point Linux at its build ---------- */
if (navigator.userAgent.includes("Linux") && !navigator.userAgent.includes("Android")) {
  for (const link of document.querySelectorAll("[data-download]")) {
    link.href = link.href.replace("oxitune-windows-x64.exe", "oxitune-linux-x64");
    for (const label of link.querySelectorAll("[data-download-label] span")) {
      label.textContent = label.textContent.replace("Windows", "Linux");
    }
  }
}

/* ---------- the big equalizer ---------- */
const eq = document.querySelector(".eq");
const bars = Array.from({ length: matchMedia("(max-width: 640px)").matches ? 16 : 36 }, () => eq.appendChild(document.createElement("i")));
const rest = bars.map((_, i) => 0.16 + 0.3 * Math.abs(Math.sin(i * 1.7) * Math.cos(i * 0.45)));
const show = (levels) => bars.forEach((bar, i) => bar.style.setProperty("--h", levels[i].toFixed(3)));
show(rest);

/* ---------- a little beat, synthesised here: no audio files, no one else's music ---------- */
let audio, master, analyser, noise, timer, step = 0, next = 0, playing = false;
const NOTE = (n) => 440 * 2 ** ((n - 69) / 12);
const BASS = [33, 29, 36, 31];
const PLUCK = [69, null, 72, null, 76, null, null, 74, null, 72, null, 69, null, null, 67, null];

function voice(type, from, to, at, length, level, cutoff) {
  const osc = audio.createOscillator();
  const gain = audio.createGain();
  osc.type = type;
  osc.frequency.setValueAtTime(from, at);
  if (to !== from) osc.frequency.exponentialRampToValueAtTime(to, at + length);
  gain.gain.setValueAtTime(level, at);
  gain.gain.exponentialRampToValueAtTime(0.001, at + length);
  let tail = gain;
  if (cutoff) {
    tail = audio.createBiquadFilter();
    tail.frequency.value = cutoff;
    gain.connect(tail);
  }
  osc.connect(gain);
  tail.connect(master);
  osc.start(at);
  osc.stop(at + length);
}

function hat(at) {
  const source = audio.createBufferSource();
  const filter = audio.createBiquadFilter();
  const gain = audio.createGain();
  source.buffer = noise;
  filter.type = "highpass";
  filter.frequency.value = 7000;
  gain.gain.setValueAtTime(0.18, at);
  gain.gain.exponentialRampToValueAtTime(0.001, at + 0.06);
  source.connect(filter).connect(gain).connect(master);
  source.start(at);
}

function schedule() {
  const sixteenth = 60 / 96 / 4;
  const time = audio.currentTime;
  // Skip missed beats after timer throttling instead of playing them all at once.
  if (next < time) {
    const missed = Math.ceil((time - next) / sixteenth);
    next += missed * sixteenth;
    step += missed;
  }
  while (next < time + 0.12) {
    const beat = step % 16;
    const root = BASS[Math.floor(step / 16) % BASS.length];
    if (beat % 4 === 0) voice("sine", 150, 45, next, 0.28, 0.9);
    if (beat % 4 === 2) hat(next);
    if (beat % 8 === 0 || beat === 6 || beat === 11) voice("sawtooth", NOTE(root), NOTE(root), next, 0.34, 0.45, 420);
    if (PLUCK[beat]) voice("triangle", NOTE(PLUCK[beat]), NOTE(PLUCK[beat]), next, 0.4, 0.22);
    next += sixteenth;
    step += 1;
  }
}

const spectrum = new Uint8Array(64);
const bins = bars.map((_, i) => Math.floor((i / bars.length) ** 1.4 * spectrum.length * 0.7));
let frame, visible = true;

function draw() {
  analyser.getByteFrequencyData(spectrum);
  for (let i = 0; i < bars.length; i++) {
    bars[i].style.transform = "scaleY(" + (0.08 + spectrum[bins[i]] * 0.92 / 255) + ")";
  }
  frame = requestAnimationFrame(draw);
}

function updateDrawing() {
  cancelAnimationFrame(frame);
  if (playing && visible && !still) frame = requestAnimationFrame(draw);
}

if (!still && window.IntersectionObserver) {
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    updateDrawing();
  }).observe(eq);
}

const now = document.querySelector("[data-now]");
const demo = document.querySelector("[data-demo]");

async function setPlaying(on) {
  if (!window.AudioContext || on === playing) return;
  if (!audio) {
    audio = new AudioContext();
    master = audio.createGain();
    analyser = audio.createAnalyser();
    master.gain.value = 0.22;
    analyser.fftSize = spectrum.length * 2;
    analyser.smoothingTimeConstant = 0.7;
    master.connect(analyser).connect(audio.destination);
    noise = audio.createBuffer(1, audio.sampleRate / 10, audio.sampleRate);
    noise.getChannelData(0).forEach((_, i, data) => { data[i] = Math.random() * 2 - 1; });
  }
  playing = on;
  document.body.classList.toggle("playing", on);
  play.setAttribute("aria-pressed", String(on));
  now.hidden = on;
  demo.hidden = !on;
  clearInterval(timer);
  updateDrawing();
  if (!on) {
    for (const bar of bars) bar.style.removeProperty("transform");
    await audio.suspend();
    return;
  }
  // A second tap can stop or restart playback before resume resolves.
  const session = ++generation;
  try {
    await audio.resume();
  } catch {
    if (session === generation) setPlaying(false);
    return;
  }
  if (!playing || session !== generation) return;
  next = audio.currentTime + 0.05;
  schedule();
  timer = setInterval(schedule, 50);
}

let generation = 0;
const play = document.querySelector("[data-play]");
const close = document.querySelector("[data-close]");
if (window.AudioContext) {
  play.hidden = false;
  close.hidden = false;
  play.addEventListener("click", () => setPlaying(!playing));
  close.addEventListener("click", () => {
    document.querySelector(".stage").classList.add("closed");
    close.hidden = true;
    setPlaying(true);
    document.querySelector(".browser").scrollIntoView({ block: "center", behavior: still ? "auto" : "smooth" });
  });
  document.addEventListener("visibilitychange", () => { if (document.hidden && playing) setPlaying(false); });
}
