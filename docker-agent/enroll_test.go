package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestEnrollmentCodeIsOneTimeAndExpires(t *testing.T) {
	dir := t.TempDir()
	cfg := config{Listen: "0.0.0.0:9876", Token: strings.Repeat("p", 32), TLS: true, AdvertiseIP: "192.0.2.10", Hostname: "dock1",
		CertFile: filepath.Join(dir, "agent.crt"), KeyFile: filepath.Join(dir, "agent.key")}
	fingerprint, _, err := ensureSelfSignedCertificate(cfg.CertFile, cfg.KeyFile, cfg.Hostname)
	if err != nil {
		t.Fatal(err)
	}
	cfg.Fingerprint = fingerprint
	now := time.Unix(1_800_000_000, 0)
	code, expires, err := enrollmentCode(cfg, "", 10*time.Minute, now)
	if err != nil {
		t.Fatal(err)
	}
	raw, err := base64.RawURLEncoding.DecodeString(strings.TrimPrefix(code, provisionPrefix))
	if err != nil {
		t.Fatal(err)
	}
	var payload enrollmentPayload
	if err := json.Unmarshal(raw, &payload); err != nil {
		t.Fatal(err)
	}
	if payload.Version != 2 || payload.Enroll == "" || strings.Contains(string(raw), cfg.Token) || payload.Expires != expires.Unix() || payload.Fingerprint != fingerprint {
		t.Fatalf("payload %s", raw)
	}
	state := &enroller{}
	if state.redeem(cfg, "wrong-token-value-0123456789", now) {
		t.Fatal("wrong token redeemed")
	}
	if !state.redeem(cfg, payload.Enroll, now.Add(time.Minute)) {
		t.Fatal("valid code rejected")
	}
	if state.redeem(cfg, payload.Enroll, now.Add(time.Minute)) {
		t.Fatal("code redeemed twice")
	}
	code2, _, err := enrollmentCode(cfg, "", time.Minute, now)
	if err != nil {
		t.Fatal(err)
	}
	raw, _ = base64.RawURLEncoding.DecodeString(strings.TrimPrefix(code2, provisionPrefix))
	_ = json.Unmarshal(raw, &payload)
	if state.redeem(cfg, payload.Enroll, now.Add(2*time.Minute)) {
		t.Fatal("expired code redeemed")
	}
	if _, _, err := enrollmentCode(config{TLS: false, Token: cfg.Token}, "", time.Minute, now); err == nil {
		t.Fatal("plain HTTP one-time code allowed")
	}
}

func TestEnrollHandlerReturnsTokenOnlyOnce(t *testing.T) {
	dir := t.TempDir()
	cfg := config{Listen: "127.0.0.1:9876", Token: strings.Repeat("q", 32), TLS: true, Hostname: "dock1", Fingerprint: strings.Repeat("a", 64),
		CertFile: filepath.Join(dir, "agent.crt"), KeyFile: filepath.Join(dir, "agent.key")}
	secret, _, err := createEnrollment(cfg, time.Minute, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(enrollHandler(cfg))
	defer srv.Close()
	post := func() (int, map[string]string) {
		req, _ := http.NewRequest(http.MethodPost, srv.URL, nil)
		req.Header.Set("Authorization", "Bearer "+secret)
		res, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer res.Body.Close()
		out := map[string]string{}
		_ = json.NewDecoder(res.Body).Decode(&out)
		return res.StatusCode, out
	}
	if status, body := post(); status != 200 || body["token"] != cfg.Token {
		t.Fatalf("first %d %v", status, body)
	}
	if status, _ := post(); status != http.StatusUnauthorized {
		t.Fatalf("second %d", status)
	}
}

func TestContainerLabelsHealthAndStats(t *testing.T) {
	got := servicesFrom([]dockerContainer{{ID: "abcdef1234567890", Names: []string{"/web"}, Image: "nginx", State: "Running", Status: "Up 3 minutes (unhealthy)",
		Labels: map[string]string{"rustproxy.enable": "true", "rustproxy.host": "shop", "com.example": "x"},
		Ports:  []dockerPort{{IP: "0.0.0.0", PrivatePort: 80, PublicPort: 8080, Type: "tcp"}}}})
	if len(got) != 1 || got[0].Labels["rustproxy.host"] != "shop" || got[0].Labels["com.example"] != "" || got[0].Container.Health != "unhealthy" || got[0].Container.State != "running" {
		t.Fatalf("service %#v %#v", got, got[0].Container)
	}
	sock := fakeEngine(t, "docker.sock", map[string]string{
		"/containers/abcdef123456/json":  `{"RestartCount":3,"State":{"Status":"running","StartedAt":"2026-11-13T10:00:00Z","Health":{"Status":"unhealthy"}}}`,
		"/containers/abcdef123456/stats": `{"cpu_stats":{"cpu_usage":{"total_usage":2000},"system_cpu_usage":20000,"online_cpus":2},"precpu_stats":{"cpu_usage":{"total_usage":1000},"system_cpu_usage":10000},"memory_stats":{"usage":5000,"limit":100000,"stats":{"inactive_file":1000}}}`,
	})
	collector := newContainerCollector()
	collector.enrich(context.Background(), sock, got)
	if got[0].Container.Health != "unhealthy" {
		t.Fatalf("health %q", got[0].Container.Health)
	}
	c := got[0].Container
	if c.RestartCount == nil || *c.RestartCount != 3 || c.CPUPercent == nil || *c.CPUPercent != 20 || *c.MemoryBytes != 4000 || *c.MemoryLimitBytes != 100000 {
		t.Fatalf("container %#v", c)
	}
}

func TestLegacyInventoryOmitsLabelsAndContainerState(t *testing.T) {
	sock := fakeEngine(t, "docker.sock", map[string]string{
		"/containers/json": `[{"Id":"abcdef1234567890","Names":["/web"],"Image":"nginx","State":"running","Status":"Up","Labels":{"rustproxy.enable":"true"},"Ports":[{"IP":"0.0.0.0","PrivatePort":80,"PublicPort":8080,"Type":"tcp"}]}]`,
	})
	cfg := config{Token: strings.Repeat("x", 24), DockerSock: sock, Hostname: "docker-a"}
	srv := httptest.NewServer(handler(cfg))
	defer srv.Close()
	req, _ := http.NewRequest(http.MethodGet, srv.URL+"/v1/inventory", nil)
	req.Header.Set("Authorization", "Bearer "+cfg.Token)
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer res.Body.Close()
	var raw map[string]any
	_ = json.NewDecoder(res.Body).Decode(&raw)
	service := raw["services"].([]any)[0].(map[string]any)
	if _, ok := service["labels"]; ok {
		t.Fatal("labels sent to legacy server")
	}
	if _, ok := service["container"]; ok {
		t.Fatal("container state sent to legacy server")
	}
}

func TestContainerWithoutHealthcheckIsReportedAsNone(t *testing.T) {
	got := servicesFrom([]dockerContainer{{ID: "fedcba9876543210", Names: []string{"/plain"}, Image: "nginx", State: "running", Status: "Up 3 minutes",
		Ports: []dockerPort{{IP: "0.0.0.0", PrivatePort: 80, PublicPort: 8081, Type: "tcp"}}}})
	if got[0].Container.Health != "" {
		t.Fatalf("health before inspect %q", got[0].Container.Health)
	}
	sock := fakeEngine(t, "docker.sock", map[string]string{
		"/containers/fedcba987654/json": `{"RestartCount":0,"State":{"Status":"running","StartedAt":"2026-11-13T10:00:00Z"}}`,
	})
	newContainerCollector().enrich(context.Background(), sock, got)
	c := got[0].Container
	if c.Health != "none" || c.State != "running" || c.CPUPercent != nil || c.MemoryBytes != nil {
		t.Fatalf("container %#v", c)
	}
}
