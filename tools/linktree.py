"""linktree SRC DST: copy a cargo target folder. Big files are hard-linked (rustc and the linkers replace them), small ones are
copied, because cargo rewrites its fingerprint and dep-info files in place and a shared one would mark stale code as fresh."""
import os, shutil, sys
src, dst = sys.argv[1:3]
for root, dirs, files in os.walk(src):
    dirs[:] = [d for d in dirs if d != 'incremental']
    out = os.path.join(dst, os.path.relpath(root, src))
    os.makedirs(out, exist_ok=True)
    for f in files:
        a, b = os.path.join(root, f), os.path.join(out, f)
        if os.path.islink(a): os.symlink(os.readlink(a), b); continue
        try: st = os.stat(a)
        except FileNotFoundError: continue
        if st.st_size > 256 * 1024: os.link(a, b)
        else: shutil.copy2(a, b)
