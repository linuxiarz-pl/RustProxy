package main

import (
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func fakeEngine(t *testing.T, name string, routes map[string]string) string {
	t.Helper()
	sock := filepath.Join(t.TempDir(), name)
	ln, err := net.Listen("unix", sock)
	if err != nil {
		t.Fatal(err)
	}
	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, ok := routes[r.URL.Path]
		if !ok {
			http.NotFound(w, r)
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(body))
	})}
	go srv.Serve(ln)
	t.Cleanup(func() { _ = srv.Close(); _ = os.Remove(sock) })
	return sock
}

func writeFile(t *testing.T, path, data string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(data), 0o644); err != nil {
		t.Fatal(err)
	}
}

func TestSystemParsers(t *testing.T) {
	l1, l5, l15, ok := parseLoadavg("0.52 0.40 0.31 2/345 6789")
	if !ok || l1 != 0.52 || l5 != 0.40 || l15 != 0.31 {
		t.Fatalf("loadavg %v %v %v %v", l1, l5, l15, ok)
	}
	memory := parseMeminfo("MemTotal:       16384 kB\nMemAvailable:    8192 kB\nSwapTotal: 0 kB\n")
	if memory["MemTotal"] != 16384*1024 || memory["MemAvailable"] != 8192*1024 {
		t.Fatalf("meminfo %#v", memory)
	}
	sample, ok := parseCPUStat("cpu  100 0 100 700 100 0 0 0 50 0\ncpu0 1 2 3 4\n")
	if !ok || sample.total != 1000 || sample.idle != 800 {
		t.Fatalf("cpu %#v", sample)
	}
	rx, tx, ok := parseNetDev("Inter-|   Receive\n face |bytes\n    lo: 100 1 0 0 0 0 0 0 100 1 0 0 0 0 0 0\n  eth0: 2000 10 0 0 0 0 0 0 3000 10 0 0 0 0 0 0\ndocker0: 50 1 0 0 0 0 0 0 60 1 0 0 0 0 0 0\nvethab12: 5 1 0 0 0 0 0 0 6 1 0 0 0 0 0 0\n  wlan0: 1 1 0 0 0 0 0 0 2 1 0 0 0 0 0 0\n")
	if !ok || rx != 2001 || tx != 3002 {
		t.Fatalf("netdev %d %d %v", rx, tx, ok)
	}
}

func TestSystemCollectorReadsProcAndPodmanEngine(t *testing.T) {
	root := t.TempDir()
	writeFile(t, root+"/proc/loadavg", "1.00 0.50 0.25 1/100 42\n")
	writeFile(t, root+"/proc/uptime", "3600.55 100.00\n")
	writeFile(t, root+"/proc/meminfo", "MemTotal: 2048 kB\nMemAvailable: 1024 kB\nSwapTotal: 512 kB\nSwapFree: 256 kB\n")
	writeFile(t, root+"/proc/stat", "cpu 10 0 10 80 0 0 0 0 0 0\n")
	writeFile(t, root+"/proc/net/dev", "eth0: 1000 1 0 0 0 0 0 0 2000 1 0 0 0 0 0 0\n")
	writeFile(t, root+"/proc/sys/kernel/osrelease", "6.12.0-test\n")
	writeFile(t, root+"/etc/os-release", "NAME=Test\nPRETTY_NAME=\"Test Linux 1\"\n")
	sock := fakeEngine(t, "podman.sock", map[string]string{
		"/info":    `{"Containers":5,"ContainersRunning":3,"Images":7,"ServerVersion":"5.4.0"}`,
		"/version": `{"Version":"5.4.0","Components":[{"Name":"Podman Engine","Version":"5.4.0"}]}`,
	})
	collector := &systemCollector{procDir: root + "/proc", etcDir: root + "/etc"}
	info := collector.collect(context.Background(), sock)
	if info.OS != "Test Linux 1" || info.Kernel != "6.12.0-test" || info.Runtime != "podman" || info.RuntimeVersion != "5.4.0" {
		t.Fatalf("identity %#v", info)
	}
	if *info.UptimeSeconds != 3600 || *info.Load1 != 1 || *info.MemoryTotalBytes != 2048*1024 || *info.ContainersRunning != 3 || *info.ContainersTotal != 5 || *info.Images != 7 {
		t.Fatalf("values %#v", info)
	}
	if info.NetworkRxBytesPerSecond != nil {
		t.Fatal("first sample must not report a rate")
	}
	collector.net.at = time.Now().Add(-2 * time.Second)
	writeFile(t, root+"/proc/net/dev", "eth0: 3000 1 0 0 0 0 0 0 2000 1 0 0 0 0 0 0\n")
	info = collector.collect(context.Background(), "")
	if info.NetworkRxBytesPerSecond == nil || *info.NetworkRxBytesPerSecond < 900 || *info.NetworkRxBytesPerSecond > 1100 || *info.NetworkTxBytesPerSecond != 0 {
		t.Fatalf("rates %#v", info)
	}
}

func TestInventorySystemInfoIsOptIn(t *testing.T) {
	sock := fakeEngine(t, "docker.sock", map[string]string{
		"/containers/json": `[]`,
		"/info":            `{"Containers":1,"ContainersRunning":1,"Images":1,"ServerVersion":"27.0.1"}`,
		"/version":         `{"Version":"27.0.1","Components":[{"Name":"Engine","Version":"27.0.1"}]}`,
	})
	cfg := config{Token: strings.Repeat("x", 24), DockerSock: sock, Hostname: "docker-a"}
	srv := httptest.NewServer(handler(cfg))
	defer srv.Close()
	get := func(path string) map[string]any {
		req, _ := http.NewRequest(http.MethodGet, srv.URL+path, nil)
		req.Header.Set("Authorization", "Bearer "+cfg.Token)
		res, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer res.Body.Close()
		var out map[string]any
		if err := json.NewDecoder(res.Body).Decode(&out); err != nil {
			t.Fatal(err)
		}
		return out
	}
	if _, ok := get("/v1/inventory")["system"]; ok {
		t.Fatal("legacy request must not receive system info")
	}
	system, ok := get("/v1/inventory?system=1")["system"].(map[string]any)
	if !ok || system["runtime"] != "docker" || system["containers_running"] != float64(1) {
		t.Fatalf("system %#v", system)
	}
}

func TestResolveSocketAndPodmanComposeLabels(t *testing.T) {
	if got := resolveSocket("unix:///run/custom.sock"); got != "/run/custom.sock" {
		t.Fatal(got)
	}
	runtimeDir := t.TempDir()
	t.Setenv("XDG_RUNTIME_DIR", runtimeDir)
	if err := os.MkdirAll(filepath.Join(runtimeDir, "podman"), 0o755); err != nil {
		t.Fatal(err)
	}
	ln, err := net.Listen("unix", filepath.Join(runtimeDir, "podman", "podman.sock"))
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	if _, err := os.Stat(defaultDockerSocket); err != nil {
		if got := resolveSocket("auto"); !strings.HasSuffix(got, "podman/podman.sock") {
			t.Fatalf("auto socket %s", got)
		}
	}
	c := dockerContainer{Names: []string{"/web_1"}, Labels: map[string]string{"io.podman.compose.project": "shop", "io.podman.compose.service": "web"}}
	key, _ := serviceIdentity(c, dockerPort{PrivatePort: 80, Type: "tcp"})
	if key != "compose:shop/web/web_1:80/tcp" {
		t.Fatal(key)
	}
}

func TestProvisionCodeRoundTrip(t *testing.T) {
	dir := t.TempDir()
	cfg := config{Listen: "0.0.0.0:9876", Token: strings.Repeat("a", 32), TLS: true, AdvertiseIP: "192.0.2.10", Hostname: "dock1",
		CertFile: filepath.Join(dir, "agent.crt"), KeyFile: filepath.Join(dir, "agent.key")}
	fingerprint, _, err := ensureSelfSignedCertificate(cfg.CertFile, cfg.KeyFile, cfg.Hostname)
	if err != nil {
		t.Fatal(err)
	}
	code, err := provisionCode(cfg, "")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(code, provisionPrefix) || strings.ContainsAny(code, "+/= \n") {
		t.Fatalf("code %q", code)
	}
	payload, err := decodeProvisionCode(code)
	if err != nil {
		t.Fatal(err)
	}
	if payload.Endpoint != "https://192.0.2.10:9876" || payload.Token != cfg.Token || payload.Fingerprint != fingerprint || payload.Name != "dock1" {
		t.Fatalf("payload %#v", payload)
	}
	if code, _ := provisionCode(cfg, "2001:db8::5"); !strings.HasPrefix(code, provisionPrefix) {
		t.Fatal("ipv6 override")
	} else if payload, _ := decodeProvisionCode(code); payload.Endpoint != "https://[2001:db8::5]:9876" {
		t.Fatalf("ipv6 endpoint %s", payload.Endpoint)
	}
	cfg.Token = "short"
	if _, err := provisionCode(cfg, ""); err == nil {
		t.Fatal("short token accepted")
	}
	if _, err := decodeProvisionCode("garbage"); err == nil {
		t.Fatal("garbage accepted")
	}
}

func TestBridgeInterfacesAreReportedSeparately(t *testing.T) {
	for name, want := range map[string]bool{"docker0": true, "br-1a2b": true, "virbr0": true, "podman0": true, "cni-podman0": true, "veth12": false, "eth0": false, "br0": false, "wg0": false} {
		if got := bridgeInterface(name); got != want {
			t.Fatalf("%s: %v", name, got)
		}
	}
	for _, item := range localHostAddresses() {
		if item.Source != "interface" || bridgeInterface(item.Interface) {
			t.Fatalf("host address %#v", item)
		}
	}
	for _, item := range bridgeHostAddresses() {
		if item.Source != "bridge" || !bridgeInterface(item.Interface) {
			t.Fatalf("bridge address %#v", item)
		}
	}
}
