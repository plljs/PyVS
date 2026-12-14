from pathlib import Path
import os,subprocess,sys
root=Path(__file__).resolve().parents[1];isolated=root/'artifacts/storage-tests-config';isolated.mkdir(parents=True,exist_ok=True)
env={**os.environ,'POEM_CONFIG_DIR':str(isolated),'POEM_CODE_PLUGIN_CACHE_DIR':str(isolated/'plugins')}
commands=[(['cargo','test','-p','poem-gui-core','--lib','--quiet'],'storage-custom-gui-core-tests-final.log'),(['cargo','test','-p','poem-cli','--lib','--quiet'],'storage-custom-cli-tests.log')]
for args,filename in commands:
 with (root/'artifacts'/filename).open('w',encoding='utf-8') as out:
  result=subprocess.run(args,cwd=root,env=env,stdout=out,stderr=subprocess.STDOUT)
 print(filename,'exit',result.returncode,flush=True)
 if result.returncode:sys.exit(result.returncode)
