"""Select the actual single Cargo test executable on either pinned native target."""
from pathlib import Path
import argparse,json,os,re,stat,sys

def cargo_rows(lines):
    # Preserve compiler failures while stdout remains exclusively executable
    # paths. Public CI source only; bounded stderr and no diagnostic artifact.
    remaining=16384
    for line in lines:
        row=json.loads(line)
        if row.get('reason')=='compiler-message' and remaining:
            message=row.get('message',{})
            if message.get('level')=='error':
                rendered=message.get('rendered') or message.get('message')
                if isinstance(rendered,str):
                    bounded=''.join('compiler: '+part+'\n' for part in rendered[:remaining].splitlines())
                    bounded=bounded[:remaining]
                    sys.stderr.write(bounded)
                    remaining-=len(bounded)
        yield row

def select(lines,workspace,target):
    if target not in ('x86_64-unknown-linux-gnu','aarch64-apple-darwin'):
        raise ValueError('unsupported target')
    candidates=[];finished=False
    root=workspace/'target'/target/'debug'
    for row in cargo_rows(lines):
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
def select_combined(lines,workspace,target):
    if target!='x86_64-unknown-linux-gnu':raise ValueError('combined Linux only')
    expected={'lightcraft_engine':('engine',['denoise','local-semantic-pilot']),'lightcraft_ui_egui':('ui-egui',['local-semantic-preview'])}
    found={};finished=False;rejected=False
    root=workspace/'target'/target/'debug'
    def refuse(reason,exe=None):
        nonlocal rejected
        # Log only the first refusal, and only the public build-tree-relative
        # shape (not arbitrary absolute paths). Continue draining Cargo JSON.
        if not rejected:
            shape='unavailable'
            if exe is not None:
                try:
                    relative=str(exe.relative_to(root))
                    shape=''.join(c if c.isascii() and (c.isalnum() or c in '/._-') else '?' for c in relative[:220])
                except ValueError:
                    shape='outside expected target debug root'
            print(f'combined selector: {reason}; executable shape={shape}',file=sys.stderr)
        rejected=True
    for row in cargo_rows(lines):
        t=row.get('target',{});name=t.get('name')
        if row.get('reason')=='build-finished':finished=row.get('success') is True
        if row.get('reason')!='compiler-artifact' or name not in expected or not row.get('profile',{}).get('test'):continue
        folder,features=expected[name]
        if name in found or t.get('kind')!=['lib'] or t.get('src_path')!=str(workspace/'crates'/folder/'src/lib.rs') or row.get('features')!=features:
            refuse('wrong combined artifact');continue
        raw=row.get('executable')
        if not isinstance(raw,str):
            refuse('missing combined executable');continue
        exe=Path(raw)
        m=re.fullmatch(re.escape(name)+r'-([0-9a-f]{16})',exe.name)
        # Match the already proven single-engine selector's exact Cargo
        # layouts. For each exact package, the build directory hash must be
        # the very same hash as this executable's owned Cargo filename.
        if not m or exe.parent not in (root/'deps',root/'build'/name.replace('_','-')/m.group(1)/'out'):
            refuse('wrong combined executable',exe);continue
        try:st=exe.lstat()
        except OSError:
            refuse('missing combined executable',exe);continue
        if not stat.S_ISREG(st.st_mode) or not st.st_mode&stat.S_IXUSR:
            refuse('combined executable refused',exe);continue
        found[name]=exe
        print(f'combined selector: {name} accepted layout='+('deps' if exe.parent==root/'deps' else 'exact-package-build-out'),file=sys.stderr)
    if rejected or not finished or set(found)!=set(expected):raise ValueError('two exact successful combined executables required')
    return found['lightcraft_engine'],found['lightcraft_ui_egui']
if __name__=='__main__':
    p=argparse.ArgumentParser();p.add_argument('--workspace',required=True,type=Path);p.add_argument('--target',required=True)
    p.add_argument('--combined',action='store_true');a=p.parse_args()
    if a.combined:
        for path in select_combined(sys.stdin,a.workspace,a.target):print(path)
    else:print(select(sys.stdin,a.workspace,a.target))
