echo '[insulr]
name=Insulr
baseurl=https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/openSUSE_Tumbleweed/
enabled=1
autorefresh=1
skip_if_unavailable=1
gpgcheck=1
repo_gpgcheck=1
pkg_gpgcheck=1
gpgkey=https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/openSUSE_Tumbleweed/repodata/repomd.xml.key' | sudo tee /etc/zypp/repos.d/insulr.repo >/dev/null
sudo zypper --non-interactive --gpg-auto-import-keys refresh insulr
sudo zypper --non-interactive install insulr
