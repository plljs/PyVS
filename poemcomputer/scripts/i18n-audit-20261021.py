"""Read-only heuristic source audit; writes evidence under artifacts/i18n-audit-20261021.
Candidates are NOT confirmed defects. No third-party dependencies.
"""
import collections, csv, json, pathlib, re

ROOT = pathlib.Path(__file__).resolve().parents[1]
OUT = ROOT / 'artifacts/i18n-audit-20261021'
OUT.mkdir(parents=True, exist_ok=True)
CJK = re.compile(r'[\u4e00-\u9fff]')
STR = re.compile(r'''"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`''')
rows, refs, files = [], [], []
for p in sorted((ROOT/'crates').rglob('*')):
    if not p.is_file() or p.suffix not in ('.rs','.ts','.tsx','.js','.jsx','.html'): continue
    rel = p.relative_to(ROOT).as_posix()
    if '/src/' not in rel or any(x in p.parts for x in ('node_modules','target','dist','legacy','locales','tests','__tests__')): continue
    if any(x in p.name for x in ('.test.', '.spec.')): continue
    source = p.read_text(encoding='utf-8-sig', errors='replace')
    # Conservative scope: stop at conventional Rust test module; may omit later production code.
    prod = re.split(r'#\[cfg\(test\)\]\s*(?:pub\s+)?mod\s+\w+', source)[0] if p.suffix=='.rs' else source
    files.append(rel)
    for n, line in enumerate(prod.splitlines(), 1):
        s = line.strip()
        if s.startswith(('//','/*','*','<!--')): continue
        for m in re.finditer(r'''\b(?:t|t_with_params|t_with_args)\(\s*['"]([\w.-]+)['"]|\btranslate\(\s*[^,\n]+,\s*['"]([\w.-]+)['"]''', line):
            refs.append(dict(file=rel,line=n,key=m.group(1) or m.group(2)))
        categories=[]
        literals=[m.group(0) for m in STR.finditer(line)]
        if any(CJK.search(v) for v in literals) or (p.suffix in ('.tsx','.jsx','.html') and re.search(r'>[^<{\n]*[\u4e00-\u9fff]',line)):
            categories.append('cjk_literal_or_jsx')
        if p.suffix in ('.tsx','.jsx') and re.search(r'''(?:title|placeholder|aria-label|label|alt)\s*=\s*['"][^'"]*[A-Za-z\u4e00-\u9fff]''',line): categories.append('jsx_literal_attribute')
        if p.suffix in ('.tsx','.jsx') and re.search(r'>\s*[A-Za-z][A-Za-z ,.!?/-]{2,}\s*<',line): categories.append('english_jsx_text')
        if re.search(r'(?:println!|eprintln!|write!|writeln!|anyhow!|bail!|#\[error|Err\(|\.context\(|\.with_context\(|setError\(|message:|showError\(|showWarning\()',line) and any(re.search(r'[A-Za-z]{2,}\s+[A-Za-z]{2,}', v) for v in literals): categories.append('english_output_or_error')
        if categories: rows.append(dict(file=rel,line=n,categories=';'.join(categories),text=s[:1400]))

def write_csv(name, items, fields):
    with (OUT/name).open('w',encoding='utf-8-sig',newline='') as f:
        w=csv.DictWriter(f,fieldnames=fields);w.writeheader();w.writerows(items)
write_csv('hardcoded-candidates.csv',rows,['file','line','categories','text'])
write_csv('translation-references.csv',refs,['file','line','key'])
locale_report={}
dicts={}
for locale in ('en-US','zh-CN'):
    p=ROOT/f'crates/poem-gui/ui/src/locales/{locale}.json'
    duplicates=[]
    def pairs(items):
        d={}
        for k,v in items:
            if k in d: duplicates.append(k)
            d[k]=v
        return d
    d=json.loads(p.read_text(encoding='utf-8-sig'),object_pairs_hook=pairs);dicts[locale]=d
    resource=ROOT/f'crates/poem-gui/resources/language/{locale}.json'
    locale_report[locale]=dict(keys=len(d),duplicates=duplicates,non_string=[k for k,v in d.items() if not isinstance(v,str)],empty=[k for k,v in d.items() if not v],resource_equal=json.loads(resource.read_text(encoding='utf-8-sig'))==d)
en,zh=dicts['en-US'],dicts['zh-CN']
common=en.keys()&zh.keys()
ph=lambda s: sorted(set(re.findall(r'(?<!\{)\{([A-Za-z_][\w]*)\}(?!\})',str(s))))
locale_report.update(only_en=sorted(en.keys()-zh.keys()),only_zh=sorted(zh.keys()-en.keys()),placeholder_mismatches=[dict(key=k,en=en[k],zh=zh[k]) for k in sorted(common) if ph(en[k])!=ph(zh[k])],en_with_cjk=[dict(key=k,value=v) for k,v in en.items() if CJK.search(str(v))],identical=[dict(key=k,value=en[k]) for k in sorted(common) if en[k]==zh[k]])
gui_refs=[r for r in refs if r['file'].startswith('crates/poem-gui/ui/src/')]
missing=[r for r in gui_refs if r['key'] not in en or r['key'] not in zh]
write_csv('gui-missing-static-keys.csv',missing,['file','line','key'])
backend_refs=[]
for rel in files:
    if not rel.startswith('crates/poem-gui/src/') or not rel.endswith('.rs'): continue
    text=(ROOT/rel).read_text(encoding='utf-8-sig')
    text=re.split(r'#\[cfg\(test\)\]\s*(?:pub\s+)?mod\s+\w+',text)[0]
    for m in re.finditer(r'GuiError::coded\(\s*"[^"]+"\s*,\s*"([^"]+)"|\.with_message_key\(\s*"([^"]+)"',text):
        key=m.group(1) or m.group(2)
        backend_refs.append(dict(file=rel,line=text.count('\n',0,m.start())+1,key=key))
backend_missing=[r for r in backend_refs if r['key'] not in en or r['key'] not in zh]
write_csv('backend-missing-message-keys.csv',backend_missing,['file','line','key'])
counts=collections.Counter(r['file'].split('/')[1] for r in rows)
filecounts=collections.Counter(r['file'] for r in rows)
summary=dict(scanned_files=len(files),candidate_lines=len(rows),candidate_files=len(filecounts),by_crate=dict(counts.most_common()),top_files=dict(filecounts.most_common(40)),gui_static_reference_count=len(gui_refs),gui_missing_static_reference_count=len(missing),backend_message_key_references=len(backend_refs),backend_missing_message_key_references=len(backend_missing),locales=locale_report)
(OUT/'summary.json').write_text(json.dumps(summary,ensure_ascii=False,indent=2),encoding='utf-8')
(OUT/'scanned-files.txt').write_text('\n'.join(files),encoding='utf-8')
print(json.dumps({k:v for k,v in summary.items() if k!='locales'},ensure_ascii=False,indent=2))
print(json.dumps({k:v for k,v in locale_report.items() if k in ('en-US','zh-CN')},ensure_ascii=False,indent=2))
print('locale issues:',{k:len(v) for k,v in locale_report.items() if isinstance(v,list)})
