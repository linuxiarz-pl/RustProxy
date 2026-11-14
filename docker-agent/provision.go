package main

import (
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"strings"
)

const provisionPrefix = "RPDA1-"

type provisionPayload struct {
	Version     int    `json:"v"`
	Name        string `json:"name"`
	Endpoint    string `json:"endpoint"`
	Token       string `json:"token"`
	Fingerprint string `json:"fingerprint,omitempty"`
	Agent       string `json:"agent"`
}

func endpointHost(cfg config, override string) string {
	if host := strings.TrimSpace(override); host != "" {
		return host
	}
	if ip := validIP(cfg.AdvertiseIP); ip != "" {
		return ip
	}
	if host, _, err := net.SplitHostPort(cfg.Listen); err == nil {
		if ip := net.ParseIP(host); ip != nil && !ip.IsUnspecified() && !ip.IsLoopback() {
			return ip.String()
		}
		if ip := net.ParseIP(host); ip == nil && host != "" && host != "localhost" {
			return host
		}
	}
	if ip := routeIP(); ip != "" {
		return ip
	}
	return "127.0.0.1"
}

func provisionEndpoint(cfg config, hostOverride string) (string, error) {
	_, port, err := net.SplitHostPort(cfg.Listen)
	if err != nil {
		return "", fmt.Errorf("invalid listen address: %w", err)
	}
	scheme := "http"
	if cfg.TLS {
		scheme = "https"
	}
	return fmt.Sprintf("%s://%s", scheme, net.JoinHostPort(endpointHost(cfg, hostOverride), port)), nil
}

func provisionCode(cfg config, hostOverride string) (string, error) {
	if !validToken(cfg.Token) {
		return "", errors.New("no valid token configured; run 'sudo rustproxy-docker-agent init'")
	}
	endpoint, err := provisionEndpoint(cfg, hostOverride)
	if err != nil {
		return "", err
	}
	payload := provisionPayload{Version: 1, Name: cfg.Hostname, Endpoint: endpoint, Token: cfg.Token, Agent: version}
	if cfg.TLS {
		fingerprint, err := certificateFingerprint(cfg.CertFile)
		if err != nil {
			return "", fmt.Errorf("TLS certificate: %w (run 'sudo rustproxy-docker-agent init')", err)
		}
		payload.Fingerprint = strings.ToLower(strings.ReplaceAll(fingerprint, ":", ""))
	}
	raw, err := json.Marshal(payload)
	if err != nil {
		return "", err
	}
	return provisionPrefix + base64.RawURLEncoding.EncodeToString(raw), nil
}

func decodeProvisionCode(code string) (provisionPayload, error) {
	var payload provisionPayload
	body, ok := strings.CutPrefix(strings.TrimSpace(code), provisionPrefix)
	if !ok {
		return payload, errors.New("not a RustProxy agent provisioning code")
	}
	raw, err := base64.RawURLEncoding.DecodeString(body)
	if err != nil {
		return payload, err
	}
	if err := json.Unmarshal(raw, &payload); err != nil {
		return payload, err
	}
	if payload.Version != 1 || payload.Endpoint == "" || !validToken(payload.Token) {
		return payload, errors.New("incomplete provisioning code")
	}
	return payload, nil
}
