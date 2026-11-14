//go:build !linux

package main

func diskUsage(string) (uint64, uint64, bool) { return 0, 0, false }
