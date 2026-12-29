curl -fsSLo ~/insulr.asc https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/Fedora_45/repodata/repomd.xml.key && sudo install -m 644 ~/insulr.asc /etc/pki/rpm-gpg/RPM-GPG-KEY-insulr && rm ~/insulr.asc
echo '[insulr]
name=Insulr
baseurl=https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/Fedora_$releasever/
enabled=1
autorefresh=1
skip_if_unavailable=1
gpgcheck=1
repo_gpgcheck=1
pkg_gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-insulr' | sudo tee /etc/yum.repos.d/insulr.repo >/dev/null
sudo rpm-ostree install --idempotent insulr
