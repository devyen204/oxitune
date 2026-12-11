// Language switch and copy buttons; the page reads fine without either.
const root = document.documentElement;
const toggle = document.querySelector("[data-toggle-lang]");

function setLanguage(lang) {
  root.lang = lang;
  toggle.textContent = lang === "vi" ? "English" : "Tiếng Việt";
}

let saved = null;
try { saved = localStorage.getItem("lang"); } catch { /* storage blocked */ }
setLanguage(saved ?? (navigator.language.startsWith("vi") ? "vi" : "en"));

toggle.hidden = false;
toggle.addEventListener("click", () => {
  setLanguage(root.lang === "vi" ? "en" : "vi");
  try { localStorage.setItem("lang", root.lang); } catch { /* storage blocked */ }
});

if (navigator.clipboard) {
  for (const button of document.querySelectorAll("[data-copy]")) {
    button.hidden = false;
    button.addEventListener("click", async () => {
      await navigator.clipboard.writeText(button.dataset.copy);
      button.classList.add("copied");
      setTimeout(() => button.classList.remove("copied"), 1500);
    });
  }
}
