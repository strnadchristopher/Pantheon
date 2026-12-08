"""Parse Linux mountinfo for the network-filesystem journal policy."""

import pytest

import sqlite_support


def _detect_network_fs(directory, mountinfo_path):
    return sqlite_support._detect_network_fs(directory, mountinfo_path=mountinfo_path)


def _mountinfo(tmp_path, lines):
    p = tmp_path / "mountinfo"
    p.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return str(p)


# Realistic mountinfo rows (id parent major:minor root mountpoint opts ... - fstype source superopts)
ROOT_EXT4 = "25 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw"


@pytest.mark.platforms("linux")
def test_network_fstypes_cover_nfs_and_smb_variants(tmp_path):
    rows = [ROOT_EXT4] + [
        f"{600 + i} 25 0:{60 + i} / /mnt/{fs.replace('.', '_')} rw - {fs} srv:/x rw"
        for i, fs in enumerate(("nfs", "nfs4", "cifs", "smb3", "fuse.sshfs"))]
    mi = _mountinfo(tmp_path, rows)
    for fs in ("nfs", "nfs4", "cifs", "smb3", "fuse_sshfs"):
        assert _detect_network_fs(f"/mnt/{fs}/home", mountinfo_path=mi) is True
    assert _detect_network_fs("/home/user/.hermes", mountinfo_path=mi) is False
