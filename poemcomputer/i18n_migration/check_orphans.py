"""找出语言文件里存在、但整个仓库源码里没有任何引用的 cli.* 键（孤儿键）。只读。"""
import json, glob, os

base = 'D:/poem/poemcomputer/'
en = json.load(open(base + 'crates/poem-gui/ui/src/locales/en-US.json', encoding='utf-8'))
keys = sorted(k for k in en if k.startswith('cli.'))
chunks = []
for root in ('crates/poem-cli/src', 'crates/poem-tui/src', 'crates/poem-i18n/src', 'crates/poem-gui/src', 'crates/poem-gui/ui/src'):
    for p in glob.glob(base + root + '/**/*', recursive=True):
        norm = p.replace(os.sep, '/')
        if norm.endswith(('.rs', '.ts', '.tsx')) and '/locales/' not in norm:
            try:
                chunks.append(open(p, encoding='utf-8', errors='ignore').read())
            except OSError:
                pass
src = '\n'.join(chunks)
orphans = [k for k in keys if k not in src]
print('cli.* keys:', len(keys), ' orphans:', len(orphans))
for k in orphans[:80]:
    print('  ', k, '|', en[k][:70])
