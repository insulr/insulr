wget -nv -O ~/insulr.asc https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/Ubuntu_26.04/Release.key && sudo install -m 644 ~/insulr.asc /etc/apt/keyrings/insulr.asc && rm ~/insulr.asc
echo 'Types: deb
URIs: https://download.opensuse.org/repositories/home:/ScriptSmith:/insulr/Ubuntu_26.04/
Suites: /
Signed-By: /etc/apt/keyrings/insulr.asc' | sudo tee /etc/apt/sources.list.d/insulr.sources >/dev/null
sudo apt-get update
sudo apt-get install -y insulr
