echo '[insulr]
name=Insulr
baseurl=https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/Fedora_$releasever/
enabled=1
autorefresh=1
skip_if_unavailable=1
gpgcheck=1
repo_gpgcheck=1
pkg_gpgcheck=1
gpgkey=https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/Fedora_$releasever/repodata/repomd.xml.key' | sudo tee /etc/yum.repos.d/insulr.repo >/dev/null
sudo dnf install -y insulr
