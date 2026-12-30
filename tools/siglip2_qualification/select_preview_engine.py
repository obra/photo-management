"""Select the actual single Cargo test executable on either pinned native target."""
from pathlib import Path
import argparse,json,os,re,stat,sys

def select(lines,workspace,target):
    if target not in ('x86_64-unknown-linux-gnu','aarch64-apple-darwin'):
        raise ValueError('unsupported target')
    candidates=[];finished=False
    root=workspace/'target'/target/'debug'
    for line in lines:
        row=json.loads(line)
        if row.get('reason')=='build-finished':finished=row.get('success') is True
        t=row.get('target',{})
        if row.get('reason')!='compiler-artifact' or t.get('name')!='lightcraft_engine' or not row.get('profile',{}).get('test'):
            continue
        if t.get('kind')!=['lib'] or t.get('src_path')!=str(workspace/'crates/engine/src/lib.rs') or row.get('features')!=['local-semantic-pilot']:
            raise ValueError('wrong engine artifact')
        exe=Path(row['executable'])
        m=re.fullmatch(r'lightcraft_engine-([0-9a-f]{16})',exe.name)
        if not m or exe.parent not in (root/'deps',root/'build/lightcraft-engine'/m.group(1)/'out'):
            raise ValueError('wrong engine executable location')
        s=exe.lstat()
        if not stat.S_ISREG(s.st_mode) or not s.st_mode&stat.S_IXUSR:
            raise ValueError('engine executable refused')
        candidates.append(exe)
    if not finished or len(candidates)!=1:raise ValueError('one successful engine executable required')
    return candidates[0]
if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--workspace',required=True,type=Path);p.add_argument('--target',required=True)
    a=p.parse_args();print(select(sys.stdin,a.workspace,a.target))
