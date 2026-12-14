import re
rows=[]
for line in open('reports/baseline_scan.txt',encoding='utf-8'):
    m=re.match(r'\s*(\d+) (\S+\.rs)',line)
    if m: rows.append((int(m.group(1)),m.group(2)))
# tui_app.rs 单独太大(约 200 处)，其余按 memos_* / 其它拆
tui=[r for r in rows if r[1]=='tui_app.rs']
memos=[r for r in rows if r[1].startswith('memos_') or r[1].startswith('memory')]
rest=[r for r in rows if r not in tui and r not in memos]
rest.sort(reverse=True)
# 把 rest 贪心分成 2 份
a,b=[],[]; sa=sb=0
for r in rest:
    if sa<=sb: a.append(r); sa+=r[0]
    else: b.append(r); sb+=r[0]
# memos 如果太多再分: 直接作为第 3 块；tui 第 4 块
blocks={'A':a,'B':b,'C':memos,'D':tui}
for k,v in blocks.items():
    print(k,sum(x[0] for x in v),len(v),' '.join(f'{n}({c})' for c,n in v))
