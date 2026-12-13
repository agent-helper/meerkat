"""Remote helper for linux_host.sh. Stdin carries the archive during sync."""
import fcntl
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys


def workspace(name, action):
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*", name):
        raise ValueError("expected a single directory name under the remote home")
    path = Path.home() / name
    created = False
    if action == "sync":
        try:
            path.mkdir(mode=0o700)
            created = True
        except FileExistsError:
            pass
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    fcntl.flock(fd, fcntl.LOCK_EX)
    os.fchdir(fd)
    info = os.fstat(fd)
    if info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError("validation directory must be private and owned by this user")
    marker = Path(".meerkat-linux-validation")
    identity = f"meerkat-linux-validation-v1 {info.st_dev} {info.st_ino}\n"
    if created:
        with marker.open("x") as output:
            output.write(identity)
    tag = marker.lstat()
    if (not stat.S_ISREG(tag.st_mode) or tag.st_uid != info.st_uid
            or tag.st_size != len(identity) or marker.read_text() != identity):
        raise ValueError("unrecognized validation directory marker")
    cache = Path("target")
    if cache.is_symlink() or (cache.exists() and not cache.is_dir()):
        raise ValueError("target cache must be a directory in the validation workspace")
    return fd


def main():
    name, action, *args = sys.argv[1:]
    fd = workspace(name, action)
    try:
        if action == "sync":
            for item in Path(".").iterdir():
                if item.name in ("target", ".meerkat-linux-validation"):
                    continue
                if item.is_symlink() or not item.is_dir():
                    item.unlink()
                else:
                    shutil.rmtree(item)
            return subprocess.run(["tar", "-xzf", "-"]).returncode
        elif action == "run":
            return subprocess.run(["bash", "-c", *args]).returncode
        else:
            raise ValueError("unknown validation action")
    finally:
        os.close(fd)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as error:
        sys.exit(f"Linux validation workspace: {error}")
