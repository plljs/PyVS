"""对所有 cli.* 键做静态渲染检查（只读）：
1. en/zh 文案里不能出现未成对的花括号或形如 {{ 的残留；
2. zh 文案不能和 en 完全相同（除非是纯标识/命令，白名单）——相同说明可能忘了翻译；
3. zh 里必须含中日韩字符（除了纯技术串）；
4. 占位符名只能是 [A-Za-z0-9_]+。
"""
import json, re, sys
base = 'D:/poem/poemcomputer/crates/poem-gui/ui/src/locales/'
en = json.load(open(base + 'en-US.json', encoding='utf-8'))
zh = json.load(open(base + 'zh-CN.json', encoding='utf-8'))
cjk = re.compile(r'[\u4e00-\u9fff]')
keys = sorted(k for k in en if k.startswith('cli.'))
problems = {'unbalanced': [], 'same_as_en': [], 'no_cjk': [], 'bad_placeholder': []}
for k in keys:
    e, z = en[k], zh.get(k, '')
    for label, text in (('en', e), ('zh', z)):
        stripped = re.sub(r'\{\w+\}', '', text)
        if '{' in stripped or '}' in stripped:
            problems['unbalanced'].append((k, label, text[:80]))
    if re.findall(r'\{([^}\w]*[^}\w][^}]*)\}', e):
        problems['bad_placeholder'].append((k, e[:80]))
    if e == z:
        problems['same_as_en'].append((k, e[:80]))
    elif not cjk.search(z):
        problems['no_cjk'].append((k, z[:80]))
print('cli.* keys:', len(keys))
for name, items in problems.items():
    print(f'{name}: {len(items)}')
    for it in items[:12]:
        print('   ', it)
