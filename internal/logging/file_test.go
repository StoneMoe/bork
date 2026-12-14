package logging

import (
	"io"
	"os"
	"path/filepath"
	"testing"
)

func TestOpenCreatesAndAppendsLog(t *testing.T) {
	path := filepath.Join(t.TempDir(), "nested", "bork.log")
	file, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(file, "first\n"); err != nil {
		t.Fatal(err)
	}
	if err := file.Close(); err != nil {
		t.Fatal(err)
	}
	file, err = Open(path)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(file, "second\n"); err != nil {
		t.Fatal(err)
	}
	if err := file.Close(); err != nil {
		t.Fatal(err)
	}
	contents, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if string(contents) != "first\nsecond\n" {
		t.Fatalf("log contents = %q", contents)
	}
}

func TestOpenRotatesOversizedLog(t *testing.T) {
	path := filepath.Join(t.TempDir(), "bork.log")
	contents := make([]byte, maxLogSize)
	if err := os.WriteFile(path, contents, 0o600); err != nil {
		t.Fatal(err)
	}
	file, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	if err := file.Close(); err != nil {
		t.Fatal(err)
	}
	if info, err := os.Stat(path + ".1"); err != nil || info.Size() != maxLogSize {
		t.Fatalf("rotated log: info=%v err=%v", info, err)
	}
}

func TestWriteRotatesDuringSession(t *testing.T) {
	path := filepath.Join(t.TempDir(), "bork.log")
	file, err := Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer file.Close()
	full := make([]byte, maxLogSize)
	for _, entry := range [][]byte{full, full[:len(full)-1], []byte("next\n")} {
		if _, err := file.Write(entry); err != nil {
			t.Fatal(err)
		}
	}
	if info, err := os.Stat(path + ".1"); err != nil || info.Size() != maxLogSize-1 {
		t.Fatalf("previous log: %v, %v", info, err)
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != "next\n" {
		t.Fatalf("current log: %q, %v", data, err)
	}
}

func TestWritersShareRotation(t *testing.T) {
	path := filepath.Join(t.TempDir(), "bork.log")
	open := func() io.WriteCloser {
		file, err := Open(path)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { file.Close() })
		return file
	}
	first, second := open(), open()
	if _, err := first.Write(make([]byte, maxLogSize)); err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(second, "second\n"); err != nil {
		t.Fatal(err)
	}
	if _, err := io.WriteString(first, "first\n"); err != nil {
		t.Fatal(err)
	}
	if info, err := os.Stat(path + ".1"); err != nil || info.Size() != maxLogSize {
		t.Fatalf("previous log: %v, %v", info, err)
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != "second\nfirst\n" {
		t.Fatalf("current log has %d bytes, err=%v", len(data), err)
	}
}
