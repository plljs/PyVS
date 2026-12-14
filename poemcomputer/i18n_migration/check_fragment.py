"""校验一个翻译片段文件: python check_fragment.py fragments/<name>.json
规则: 必须是 {"en": {key: text}, "zh": {key: text}}; 两边键集相同; 占位符 {name} 集合一致;
键必须以 "cli." 开头, 且在语言文件和其它片段里都不重复; 文案不能是空串。
"""
import json, re, sys, glob, os

base = 'D:/poem/poemcomputer/'
frag = sys.argv[1]
d = json.load(open(frag, encoding='utf-8'))
en, zh = d['en'], d['zh']
ok = True


def bad(message):
    global ok
    ok = False
    print('FAIL', message)


if set(en) != set(zh):
    bad('键集不一致: 仅en=%s 仅zh=%s' % (sorted(set(en) - set(zh))[:5], sorted(set(zh) - set(en))[:5]))


def placeholders(text):
    return sorted(re.findall(r'\{(\w+)\}', text))


for key in en:
    if not key.startswith('cli.'):
        bad('键必须以 cli. 开头: ' + key)
    if key in zh and placeholders(en[key]) != placeholders(zh[key]):
        bad('占位符不一致 %s: %s vs %s' % (key, placeholders(en[key]), placeholders(zh[key])))
    if not zh.get(key, '').strip() or not en[key].strip():
        bad('空文案 ' + key)

existing = json.load(open(base + 'crates/poem-gui/ui/src/locales/en-US.json', encoding='utf-8'))
existing_zh = json.load(open(base + 'crates/poem-gui/ui/src/locales/zh-CN.json', encoding='utf-8'))
others = {}
for path in glob.glob(base + 'i18n_migration/fragments/*.json'):
    if os.path.abspath(path) == os.path.abspath(frag):
        continue
    for key in json.load(open(path, encoding='utf-8'))['en']:
        others[key] = os.path.basename(path)
for key in en:
    # 已经合并进语言文件的键：文案完全一致就没问题（合并是幂等的）；文案不同才是冲突。
    if key in existing and (existing[key] != en[key] or existing_zh.get(key) != zh.get(key)):
        bad('键已存在于语言文件且文案不同: ' + key)
    if key in others:
        bad('键与另一个片段 %s 重复: %s' % (others[key], key))
print(len(en), 'keys', 'OK' if ok else 'FAILED')
sys.exit(0 if ok else 1)
