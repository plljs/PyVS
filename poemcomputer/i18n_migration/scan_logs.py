"""统计 poem-cli 里 tracing 日志宏带的英文/中文文案条数（只读）。
区分：只含稳定标识（无空格、形如 key=value）的不算；含完整句子的算"可读日志文案"。
"""
import re, glob, collections, sys

ROOT = 'D:/poem/poemcomputer/crates/poem-cli/src/'
CJK = re.compile(r'[\u4e00-\u9fff]')
LEVELS = re.compile(r'(?:tracing::)?(error|warn|info|debug|trace)!\(')
LIT = re.compile(r'"((?:[^"\\]|\\.)*)"')

by_level = collections.Counter()
by_file = collections.Counter()
samples = []
for p in sorted(glob.glob(ROOT + '*.rs')):
    src = open(p, encoding='utf-8', errors='ignore').read()
    m = re.search(r'#\[cfg\(test\)\]\s*\n\s*(?:pub\s+)?mod\s+\w*tests?\w*\s*\{', src)
    body = src if m is None else src[:m.start()]
    name = p.replace('\\', '/').split('/')[-1]
    for mm in LEVELS.finditer(body):
        segment = body[mm.end():mm.end() + 300]
        lits = [x for x in LIT.findall(segment.split(');')[0]) if len(x.strip()) > 8 and (' ' in x.strip() or CJK.search(x))]
        if lits:
            by_level[mm.group(1)] += 1
            by_file[name] += 1
            if len(samples) < 12:
                samples.append((name, mm.group(1), lits[0][:80]))

print('readable log messages:', sum(by_level.values()), dict(by_level))
print('top files:', by_file.most_common(8))
for item in samples:
    print('  ', item)
