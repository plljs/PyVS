import sys, os
root = sys.argv[1]
p = os.path.join(root, 'components', 'downloads-page.tsx')
s = open(p, encoding='utf8').read()

s = s.replace('import { Container } from "./container";',
              'import { Container } from "./container";\nimport { Logo } from "./icons/logo";', 1)

# PlatformIcon: white glyph, size via className
a = s.index('const PlatformIcon')
b = s.index('function detectPlatform')
s = s[:a] + '''const PlatformIcon = ({ name, className }: { name: PlatformKey; className?: string }) => (
  <svg viewBox="0 0 24 24" className={className} fill="currentColor" aria-hidden="true"><path d={ICONS[name]} /></svg>
);

''' + s[b:]

a = s.index('const move =')
s = s[:a] + '''export const DownloadsPage = () => {
  const { t } = useI18n();
  const { config, isLoading, error } = useSiteConfig();
  const latest = latestPerPlatform(config.downloads);
  const [current, setCurrent] = useState<PlatformKey>();
  const [picked, setPicked] = useState<PlatformKey>();
  useEffect(() => setCurrent(detectPlatform()), []);

  const firstAvailable = PLATFORMS.find((p) => latest.has(p.key))?.key;
  const active: PlatformKey | undefined = picked ?? (current && latest.has(current) ? current : firstAvailable);
  const activeItems = active ? latest.get(active) ?? [] : [];
  const activeName = PLATFORMS.find((p) => p.key === active)?.name;
  const releases = PLATFORMS.filter((p) => latest.has(p.key));

  return (
    <div className="dl-page">
      <Container className="relative min-h-[70vh] pt-[7rem] pb-[8rem]">
        <header className="dl-hero">
          <Logo className="dl-logo" />
          <h1>{t("downloadPage.title")}</h1>
          <p>{t("downloadPage.description")}</p>
        </header>

        {isLoading ? <p className="text-center text-grey">{t("common.loading")}</p> : error ? <p className="text-center text-grey">{t("siteConfig.unavailable")}</p> : (
          <>
            <section className="dl-panel" key={active ?? "none"}>
              {active ? (
                <>
                  <div className="dl-panel-head">
                    <span style={{ color: `rgb(${ACCENTS[active]})` }}><PlatformIcon name={active} className="h-[2.6rem] w-[2.6rem]" /></span>
                    <div>
                      <h2>PoemAI for {activeName}</h2>
                      <p>v{activeItems[0].version.replace(/^v/, "")}</p>
                    </div>
                  </div>
                  <div className="dl-actions">
                    {activeItems.map((item, i) => (
                      <div key={item.url + i} className="dl-action">
                        <a className="dl-btn" onClick={ripple} style={{ "--accent": ACCENTS[active] } as React.CSSProperties}
                          href={item.url} rel="noopener noreferrer" download={item.url.startsWith("/") ? "" : undefined}>
                          {item.label || (activeItems.length > 1 && item.arch ? `${t("downloadPage.download")} · ${item.arch}` : t("downloadPage.download"))}
                        </a>
                        <p>{[item.arch, formatSize(item.size)].filter(Boolean).join(" · ")}</p>
                        {item.sha256 && <details><summary>SHA-256</summary><code>{item.sha256}</code></details>}
                      </div>
                    ))}
                  </div>
                  {activeItems[0].notes && <p className="dl-notes">{activeItems[0].notes}</p>}
                </>
              ) : <p className="py-10 text-center text-grey">{t("siteConfig.empty")}</p>}
            </section>

            {releases.length > 0 && (
              <ul className="dl-list">
                {releases.map(({ key, name }) => (
                  <li key={key}>
                    <button type="button" onClick={() => setPicked(key)}>
                      <span>PoemAI {latest.get(key)![0].version.replace(/^v/, "")} for {name}</span>
                      <em>{formatSize(latest.get(key)![0].size)}</em>
                    </button>
                  </li>
                ))}
              </ul>
            )}

            <nav className="dl-dock" aria-label="platforms">
              {PLATFORMS.map(({ key, name }) => {
                const available = latest.has(key);
                return (
                  <button key={key} type="button" aria-pressed={active === key}
                    className={`dl-orb ${active === key ? "dl-orb-active" : ""} ${available ? "" : "dl-orb-off"}`}
                    style={{ "--accent": ACCENTS[key] } as React.CSSProperties}
                    onClick={(e) => { ripple(e); if (available) setPicked(key); }}>
                    <PlatformIcon name={key} className="h-[3.6rem] w-[3.6rem]" />
                    <span>{name}</span>
                    {!available && <small>{t("downloadPage.comingSoon")}</small>}
                    {current === key && <i className="dl-dot" title={t("downloadPage.recommended")} />}
                  </button>
                );
              })}
            </nav>
          </>
        )}
      </Container>
    </div>
  );
};
'''
# ripple helper must exist before component
s = s.replace('export const DownloadsPage', '''const ripple = (event: React.MouseEvent<HTMLElement>) => {
  const el = event.currentTarget;
  const rect = el.getBoundingClientRect();
  const dot = document.createElement("span");
  const size = Math.max(rect.width, rect.height) * 2;
  dot.className = "dl-ripple";
  dot.style.cssText = `width:${size}px;height:${size}px;left:${event.clientX - rect.left - size / 2}px;top:${event.clientY - rect.top - size / 2}px`;
  el.appendChild(dot);
  setTimeout(() => dot.remove(), 700);
};

export const DownloadsPage''', 1)
open(p, 'w', encoding='utf8').write(s)

c = os.path.join(root, 'styles', 'globals.css')
css = open(c, encoding='utf8').read()
css = css[:css.index('/* ---------- download page ---------- */')] + '''/* ---------- download page ---------- */
.dl-page { position: relative; overflow: hidden;
  background: radial-gradient(60rem 36rem at 50% 0%, rgba(120,119,198,.28), transparent 70%), radial-gradient(40rem 30rem at 85% 90%, rgba(69,94,181,.18), transparent 70%); }
.dl-hero { display: flex; flex-direction: column; align-items: center; text-align: center; animation: dl-in .7s ease both; }
.dl-logo { width: 7.2rem; height: 7.2rem; filter: drop-shadow(0 0 2.4rem rgba(120,119,198,.55)); animation: dl-float 6s ease-in-out infinite; }
.dl-hero h1 { margin-top: 2rem; font-size: 5.2rem; font-weight: 500; letter-spacing: .02em; background: linear-gradient(180deg,#fff,#b4bcd0); -webkit-background-clip: text; background-clip: text; color: transparent; }
.dl-hero p { margin-top: 1.2rem; color: #858699; font-size: 1.5rem; max-width: 52rem; }
.dl-panel { max-width: 76rem; margin: 5rem auto 0; padding: 3rem; border: 1px solid rgba(255,255,255,.09); border-radius: 2.4rem; background: linear-gradient(180deg, rgba(255,255,255,.06), rgba(255,255,255,.02)); backdrop-filter: blur(14px); animation: dl-in .45s ease both; }
.dl-panel-head { display: flex; align-items: center; gap: 1.6rem; }
.dl-panel-head h2 { font-size: 2.4rem; font-weight: 500; color: #fff; }
.dl-panel-head p { margin-top: .4rem; color: #858699; font-size: 1.4rem; }
.dl-actions { display: grid; gap: 2rem; margin-top: 2.6rem; grid-template-columns: repeat(auto-fit, minmax(24rem, 1fr)); }
.dl-action p { margin-top: 1rem; text-align: center; font-size: 1.3rem; color: #858699; }
.dl-action details { margin-top: .4rem; font-size: 1.3rem; color: #858699; text-align: center; }
.dl-action summary { cursor: pointer; } .dl-action summary:hover { color: #fff; }
.dl-action code { display: block; margin-top: .8rem; font-size: 1.1rem; line-height: 1.6rem; word-break: break-all; user-select: all; }
.dl-notes { margin-top: 2rem; padding-top: 2rem; border-top: 1px solid rgba(255,255,255,.08); color: #858699; font-size: 1.4rem; line-height: 2.2rem; white-space: pre-wrap; }
.dl-btn { position: relative; display: block; overflow: hidden; text-align: center; padding: 1.4rem 2rem; border-radius: 9999px; font-size: 1.6rem; font-weight: 500; color: #000212; background: #fff; transition: transform .2s ease, box-shadow .25s ease, background .25s ease; }
.dl-btn:hover { background: rgb(var(--accent)); transform: translateY(-2px); box-shadow: 0 1rem 3rem -.8rem rgba(var(--accent), .85); }
.dl-btn:active { transform: scale(.97); }
.dl-list { max-width: 76rem; margin: 4rem auto 0; padding-top: 1.2rem; border-top: 1px solid rgba(255,255,255,.1); }
.dl-list button { display: flex; width: 100%; justify-content: space-between; padding: 1.3rem .4rem; font-size: 1.6rem; color: #b4bcd0; text-align: left; border-radius: .8rem; transition: color .2s ease, background .2s ease, padding .2s ease; }
.dl-list button:hover { color: #fff; background: rgba(255,255,255,.05); padding-left: 1.4rem; padding-right: 1.4rem; }
.dl-list em { font-style: normal; color: #858699; }
.dl-dock { display: flex; justify-content: center; flex-wrap: wrap; gap: 2rem; margin-top: 7rem; }
.dl-orb { position: relative; overflow: hidden; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: .8rem; width: 15rem; height: 15rem; border-radius: 9999px;
  color: #dfe3ee; font-size: 1.4rem; background: radial-gradient(circle at 30% 20%, rgba(var(--accent), .22), rgba(255,255,255,.04) 70%); border: 1px solid rgba(255,255,255,.1);
  transition: transform .35s cubic-bezier(.3,1.5,.5,1), box-shadow .3s ease, border-color .3s ease, color .3s ease; }
.dl-orb:hover { transform: translateY(-1rem) scale(1.07); color: #fff; border-color: rgba(var(--accent), .7); box-shadow: 0 2rem 4rem -1.2rem rgba(var(--accent), .65); }
.dl-orb:active { transform: translateY(-.4rem) scale(.96); }
.dl-orb svg { color: rgb(var(--accent)); transition: transform .35s cubic-bezier(.3,1.6,.5,1); }
.dl-orb:hover svg { transform: scale(1.18) rotate(-6deg); }
.dl-orb small { font-size: 1.1rem; color: #858699; }
.dl-orb-active { border-color: rgba(var(--accent), .85); box-shadow: 0 0 0 .3rem rgba(var(--accent), .18), 0 1.6rem 4rem -1.4rem rgba(var(--accent), .7); }
.dl-orb-off { opacity: .5; cursor: default; }
.dl-orb-off:hover { transform: none; box-shadow: none; border-color: rgba(255,255,255,.1); }
.dl-dot { position: absolute; top: 1.6rem; right: 2.6rem; width: .9rem; height: .9rem; border-radius: 9999px; background: rgb(var(--accent)); box-shadow: 0 0 1.2rem rgb(var(--accent)); }
.dl-ripple { position: absolute; border-radius: 9999px; background: rgba(255,255,255,.28); transform: scale(0); animation: dl-ripple .65s ease-out forwards; pointer-events: none; }
.dl-btn .dl-ripple { background: rgba(0,2,18,.25); }
@keyframes dl-ripple { to { transform: scale(1); opacity: 0; } }
@keyframes dl-in { from { opacity: 0; transform: translateY(1.6rem); } to { opacity: 1; transform: none; } }
@keyframes dl-float { 0%,100% { transform: translateY(0); } 50% { transform: translateY(-.8rem); } }
@media (max-width: 720px) { .dl-orb { width: 11rem; height: 11rem; } .dl-orb svg { width: 2.8rem; height: 2.8rem; } .dl-dock { gap: 1.2rem; } .dl-hero h1 { font-size: 3.6rem; } }
@media (prefers-reduced-motion: reduce) { .dl-logo, .dl-hero, .dl-panel { animation: none; } .dl-orb, .dl-btn { transition: none; } }
'''
open(c, 'w', encoding='utf8').write(css)
