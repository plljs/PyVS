import sys, os
root = sys.argv[1]
p = os.path.join(root, 'components', 'downloads-page.tsx')
s = open(p, encoding='utf8').read()

s = s.replace('const ICONS:', '''const ACCENTS: Record<PlatformKey, string> = {
  android: "61, 220, 132",
  windows: "0, 164, 239",
  macos: "200, 205, 220",
  ios: "10, 132, 255",
  harmony: "255, 74, 74",
  linux: "255, 190, 40",
};

const ICONS:''', 1)
s = s.replace('<svg viewBox="0 0 24 24" className="h-10 w-10 fill-current" aria-hidden="true">',
              '<svg viewBox="0 0 24 24" className="h-[3.2rem] w-[3.2rem]" style={{ fill: `rgb(${ACCENTS[name]})` }} aria-hidden="true">')

a = s.index('export const DownloadsPage')
s = s[:a] + '''const move = (event: React.MouseEvent<HTMLElement>) => {
  const el = event.currentTarget;
  const rect = el.getBoundingClientRect();
  const x = event.clientX - rect.left, y = event.clientY - rect.top;
  el.style.setProperty("--mx", `${x}px`);
  el.style.setProperty("--my", `${y}px`);
  el.style.setProperty("--rx", `${((y / rect.height) - 0.5) * -6}deg`);
  el.style.setProperty("--ry", `${((x / rect.width) - 0.5) * 6}deg`);
};
const leave = (event: React.MouseEvent<HTMLElement>) => {
  const el = event.currentTarget;
  el.style.setProperty("--rx", "0deg");
  el.style.setProperty("--ry", "0deg");
};
const ripple = (event: React.MouseEvent<HTMLElement>) => {
  const el = event.currentTarget;
  const rect = el.getBoundingClientRect();
  const dot = document.createElement("span");
  const size = Math.max(rect.width, rect.height) * 2;
  dot.className = "dl-ripple";
  dot.style.cssText = `width:${size}px;height:${size}px;left:${event.clientX - rect.left - size / 2}px;top:${event.clientY - rect.top - size / 2}px`;
  el.appendChild(dot);
  setTimeout(() => dot.remove(), 700);
};

export const DownloadsPage = () => {
  const { t } = useI18n();
  const { config, isLoading, error } = useSiteConfig();
  const latest = latestPerPlatform(config.downloads);
  const [current, setCurrent] = useState<PlatformKey>();
  useEffect(() => setCurrent(detectPlatform()), []);

  return (
    <Container className="min-h-[60vh] pt-[6.4rem] pb-[10rem]">
      <h1 className="mb-3 bg-gradient-to-b from-white to-primary-text bg-clip-text text-center text-6xl font-medium text-transparent">{t("downloadPage.title")}</h1>
      <p className="mx-auto mb-14 max-w-2xl text-center text-grey">{t("downloadPage.description")}</p>
      {isLoading ? <p className="text-center text-grey">{t("common.loading")}</p> : error ? <p className="text-center text-grey">{t("siteConfig.unavailable")}</p> : (
        <div className="dl-row">
          {PLATFORMS.map(({ key, name }, index) => {
            const items = latest.get(key) ?? [];
            const available = items.length > 0;
            const isCurrent = current === key;
            return (
              <article key={key} onMouseMove={move} onMouseLeave={leave}
                className={`dl-card ${available ? "" : "dl-card-off"} ${isCurrent ? "dl-card-current" : ""}`}
                style={{ "--accent": ACCENTS[key], animationDelay: `${index * 70}ms` } as React.CSSProperties}>
                <div className="dl-glow" />
                <div className="dl-body">
                  <div className="flex items-start justify-between">
                    <div className="dl-icon"><PlatformIcon name={key} /></div>
                    {isCurrent && <span className="dl-badge">{t("downloadPage.recommended")}</span>}
                  </div>
                  <h2 className="mt-8 text-2xl font-medium text-white">{name}</h2>
                  <p className="mt-2 text-sm text-grey">{available ? `v${items[0].version.replace(/^v/, "")}` : t("downloadPage.comingSoon")}</p>
                  <div className="mt-auto flex flex-col gap-5 pt-10">
                    {available ? items.map((item, i) => (
                      <div key={item.url + i}>
                        <a className="dl-btn" onClick={ripple}
                          href={item.url} rel="noopener noreferrer" download={item.url.startsWith("/") ? "" : undefined}>
                          {item.label || (items.length > 1 && item.arch ? `${t("downloadPage.download")} · ${item.arch}` : t("downloadPage.download"))}
                        </a>
                        <p className="mt-3 text-center text-xs text-grey">{[item.arch, formatSize(item.size)].filter(Boolean).join(" · ")}</p>
                        {item.sha256 && <details className="mt-1 text-xs text-grey"><summary className="cursor-pointer text-center hover:text-white">SHA-256</summary><code className="mt-2 block break-all select-all text-[1.1rem] leading-5">{item.sha256}</code></details>}
                      </div>
                    )) : <span className="dl-btn dl-btn-off">{t("downloadPage.comingSoon")}</span>}
                  </div>
                </div>
              </article>
            );
          })}
        </div>
      )}
    </Container>
  );
};
'''
open(p, 'w', encoding='utf8').write(s)

css = '''
/* ---------- download page ---------- */
.dl-row { display: flex; gap: 1.6rem; overflow-x: auto; padding: 1rem 2rem 2rem; margin: 0 -2rem; scroll-snap-type: x mandatory; perspective: 1200px; }
@media (min-width: 1024px) { .dl-row { display: grid; grid-template-columns: repeat(6, minmax(0, 1fr)); overflow: visible; margin: 0; padding: 1rem 0 2rem; } }
.dl-card {
  --mx: 50%; --my: 0%; --rx: 0deg; --ry: 0deg;
  position: relative; flex: 0 0 24rem; min-height: 46rem; scroll-snap-align: start; border-radius: 2rem; cursor: default;
  background: linear-gradient(160deg, rgba(var(--accent), 0.10), rgba(255,255,255,0.025) 45%, rgba(255,255,255,0.02));
  border: 1px solid rgba(255,255,255,0.09);
  transform: rotateX(var(--rx)) rotateY(var(--ry)) translateY(0);
  transition: transform .25s ease, border-color .25s ease, box-shadow .3s ease;
  animation: dl-in .7s ease both; overflow: hidden;
}
@media (min-width: 1024px) { .dl-card { flex: initial; } }
.dl-card:hover { transform: rotateX(var(--rx)) rotateY(var(--ry)) translateY(-8px); border-color: rgba(var(--accent), 0.55); box-shadow: 0 2.4rem 5rem -1.6rem rgba(var(--accent), 0.45); }
.dl-card:active { transform: rotateX(var(--rx)) rotateY(var(--ry)) translateY(-4px) scale(.985); }
.dl-glow { position: absolute; inset: 0; opacity: 0; transition: opacity .3s ease; pointer-events: none;
  background: radial-gradient(28rem circle at var(--mx) var(--my), rgba(var(--accent), 0.22), transparent 60%); }
.dl-card:hover .dl-glow { opacity: 1; }
.dl-body { position: relative; display: flex; flex-direction: column; height: 100%; min-height: 46rem; padding: 2.4rem 2rem; }
.dl-icon { display: grid; place-items: center; width: 6.4rem; height: 6.4rem; border-radius: 1.8rem;
  background: rgba(var(--accent), 0.14); border: 1px solid rgba(var(--accent), 0.35); box-shadow: 0 0 3rem -0.5rem rgba(var(--accent), 0.55) inset;
  transition: transform .35s cubic-bezier(.3,1.6,.5,1); }
.dl-card:hover .dl-icon { transform: scale(1.12) rotate(-6deg); }
.dl-badge { padding: .4rem 1rem; border-radius: 9999px; font-size: 1.1rem; color: rgb(var(--accent)); background: rgba(var(--accent), 0.14); border: 1px solid rgba(var(--accent), 0.4); white-space: nowrap; }
.dl-card-current { border-color: rgba(var(--accent), 0.5); box-shadow: 0 0 0 1px rgba(var(--accent), 0.25), 0 1.6rem 4rem -2rem rgba(var(--accent), 0.5); }
.dl-card-off { opacity: .55; }
.dl-card-off:hover { opacity: .8; }
.dl-btn { position: relative; display: block; overflow: hidden; text-align: center; padding: 1.1rem 1.4rem; border-radius: 9999px;
  font-size: 1.4rem; font-weight: 500; color: #000212; background: #fff; transition: transform .2s ease, box-shadow .25s ease, background .25s ease; }
.dl-btn:hover { background: rgb(var(--accent)); box-shadow: 0 .8rem 2.4rem -.6rem rgba(var(--accent), 0.8); transform: translateY(-2px); }
.dl-btn:active { transform: scale(.96); }
.dl-btn-off { background: transparent; color: #858699; border: 1px dashed rgba(255,255,255,0.18); pointer-events: none; }
.dl-ripple { position: absolute; border-radius: 9999px; background: rgba(0,2,18,0.28); transform: scale(0); animation: dl-ripple .65s ease-out forwards; pointer-events: none; }
@keyframes dl-ripple { to { transform: scale(1); opacity: 0; } }
@keyframes dl-in { from { opacity: 0; transform: translateY(2.4rem); } to { opacity: 1; } }
@media (prefers-reduced-motion: reduce) { .dl-card, .dl-icon, .dl-btn { transition: none; animation: none; } .dl-card:hover { transform: none; } }
'''
open(os.path.join(root, 'styles', 'globals.css'), 'a', encoding='utf8').write(css)
