"""把 fragments/*.json 合并进 GUI 的两个语言源文件（en-US / zh-CN）。可重复运行（幂等）。

规则:
- 键已存在且文案相同: 跳过; 键已存在但文案不同: 报冲突并中止, 不覆盖。
- 合并后两个文件键集必须仍然一致, JSON 必须合法。
- 只追加到文件末尾对象内, 保持原有键顺序和格式(2 空格缩进)。
"""
import json, glob, os, sys, re

base = 'D:/poem/poemcomputer/'
paths = {
    'en': base + 'crates/poem-gui/ui/src/locales/en-US.json',
    'zh': base + 'crates/poem-gui/ui/src/locales/zh-CN.json',
}
frags = {'en': {}, 'zh': {}}
origin = {}
for f in sorted(glob.glob(base + 'i18n_migration/fragments/*.json')):
    d = json.load(open(f, encoding='utf-8'))
    for lang in ('en', 'zh'):
        for k, v in d[lang].items():
            frags[lang][k] = v
            origin[k] = os.path.basename(f)

existing = {lang: json.load(open(p, encoding='utf-8')) for lang, p in paths.items()}
ph = lambda s: sorted(re.findall(r'\{(\w+)\}', s))
conflicts = []
adds = {'en': {}, 'zh': {}}
for k in frags['en']:
    for lang in ('en', 'zh'):
        if k in existing[lang]:
            if existing[lang][k] != frags[lang][k]:
                conflicts.append((k, lang, origin[k]))
        else:
            adds[lang][k] = frags[lang][k]
    if ph(frags['en'][k]) != ph(frags['zh'][k]):
        conflicts.append((k, 'placeholder', origin[k]))
if conflicts:
    print('CONFLICTS', len(conflicts))
    for c in conflicts[:20]:
        print(' ', c)
    sys.exit(1)

for lang, p in paths.items():
    if not adds[lang]:
        continue
    text = open(p, encoding='utf-8').read().rstrip()
    assert text.endswith('}'), p
    body = text[:-1].rstrip()
    extra = ''.join(',\n  %s: %s' % (json.dumps(k, ensure_ascii=False), json.dumps(v, ensure_ascii=False)) for k, v in adds[lang].items())
    new_text = body + extra + '\n}\n'
    json.loads(new_text)
    open(p, 'w', encoding='utf-8').write(new_text)

en = json.load(open(paths['en'], encoding='utf-8'))
zh = json.load(open(paths['zh'], encoding='utf-8'))
print('added en=%d zh=%d; totals en=%d zh=%d; keysets equal for cli.*: %s' % (
    len(adds['en']), len(adds['zh']), len(en), len(zh),
    {k for k in en if k.startswith('cli.')} == {k for k in zh if k.startswith('cli.')}))
