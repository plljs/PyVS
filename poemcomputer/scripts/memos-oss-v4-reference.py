"""Run pinned official OSS SDK v2 SignerV4 AST, without reimplementing signing."""
import ast,datetime,hashlib,hmac,json,urllib.request
from email.utils import format_datetime
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import urlsplit,quote,SplitResult
commit='df3759a0bf98c679e637116157338b5ca94b0906'
url=f'https://raw.githubusercontent.com/aliyun/alibabacloud-oss-python-sdk-v2/{commit}/alibabacloud_oss_v2/signer/v4.py'
source=urllib.request.urlopen(url).read().decode('utf-8')
ns=dict(datetime=datetime,format_datetime=format_datetime,urlsplit=urlsplit,quote=quote,SplitResult=SplitResult,sha256=hashlib.sha256,hmac=hmac,Signer=object)
nodes=[n for n in ast.parse(source).body if isinstance(n,(ast.ClassDef,ast.FunctionDef))]
tree=ast.Module(body=[ast.ImportFrom(module='__future__',names=[ast.alias(name='annotations')],level=0)]+nodes,type_ignores=[])
exec(compile(ast.fix_missing_locations(tree),'original-oss-sdk-v4','exec'),ns)
cases=[]
for method,key,token in [('PUT','skills/u/demo.zip',None),('PUT','skills/中文 空格+#%/demo.zip','sts-token+/='),('DELETE','skills/u/demo.zip',None),('DELETE','skills/u/file %name.zip','temporary-token')]:
 headers={'content-type':'application/zip'} if method=='PUT' else {}
 request=SimpleNamespace(method=method,url='https://test-bucket.oss-cn-hangzhou.aliyuncs.com/'+quote(key,safe='/'),headers=headers)
 ctx=SimpleNamespace(credentials=SimpleNamespace(access_key_id='test-id',access_key_secret='test-secret',security_token=token),request=request,region='cn-hangzhou',product='oss',bucket='test-bucket',key=key,additional_headers=set(),signing_time=datetime.datetime(2026,10,16,10,20,30,tzinfo=datetime.timezone.utc),clock_offset=0)
 ns['SignerV4']()._auth_header(ctx)
 cases.append(dict(method=method,key=key,token=token,headers={key.lower():value for key,value in headers.items()}))
Path('crates/poem-api/tests/fixtures/oss_v4_reference.json').parent.mkdir(parents=True,exist_ok=True)
Path('crates/poem-api/tests/fixtures/oss_v4_reference.json').write_text(json.dumps(dict(source_url=url,source_sha256=hashlib.sha256(source.encode()).hexdigest(),cases=cases),ensure_ascii=False,indent=2),encoding='utf-8')
