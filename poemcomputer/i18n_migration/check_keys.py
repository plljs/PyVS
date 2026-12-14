"""核对 poem-cli 源码里实际用到的 t("...")/t_with_params("...") 键都存在于语言文件, 并且占位符匹配。只读。"""
import re, glob, json, sys
base = 'D:/poem/poemcomputer/'
en = json.load(open(base + 'crates/poem-gui/ui/src/locales/en-US.json', encoding='utf-8'))
zh = json.load(open(base + 'crates/poem-gui/ui/src/locales/zh-CN.json', encoding='utf-8'))
use = re.compile(r'\b(t|t_with_params)\(\s*"([^"]+)"(.*?)\)', re.S)
ph = lambda s: set(re.findall(r'\{(\w+)\}', s))
missing, badph, used = [], [], set()
for p in sorted(glob.glob(base + 'crates/poem-cli/src/*.rs')):
    src = open(p, encoding='utf-8', errors='ignore').read()
    for m in re.finditer(r'\b(t|t_with_params)\(\s*"([A-Za-z0-9_.]+)"', src):
        key = m.group(2)
        if not key.startswith('cli.'):
            continue
        used.add(key)
        line = src.count('\n', 0, m.start()) + 1
        if key not in en or key not in zh:
            missing.append((p.split('/')[-1], line, key))
            continue
        if m.group(1) == 't_with_params':
            # 从键之后找参数数组 `&[ ... ]`，按方括号配平截取，避免把相邻调用的参数算进来。
            tail = src[m.end():]
            start = re.match(r'\s*,\s*&\[', tail)
            call = None
            if start:
                depth, i = 1, start.end()
                while i < len(tail) and depth:
                    depth += {'[': 1, ']': -1}.get(tail[i], 0)
                    i += 1
                call = tail[start.end():i - 1]
            if call is not None:
                # 只取最外层元组的第一个字符串字面量作为参数名。
                given = set(re.findall(r'\(\s*"(\w+)"\s*,', call))
                need = ph(en[key])
                if given != need:
                    badph.append((p.split('/')[-1], line, key, sorted(need), sorted(given)))
        else:
            if ph(en[key]):
                badph.append((p.split('/')[-1], line, key, sorted(ph(en[key])), 'no params given'))
print('distinct cli.* keys used in source:', len(used))
print('missing from language files:', len(missing))
for x in missing[:30]: print('  MISSING', x)
print('placeholder mismatches:', len(badph))
for x in badph[:30]: print('  PH', x)
sys.exit(1 if missing or badph else 0)
