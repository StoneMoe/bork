package logging

import (
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sync"
)

const maxLogSize = 4 << 20

type rotatingFile struct {
	mu     sync.Mutex
	path   string
	file   *os.File
	size   int64
	closed bool
}

func Open(path string) (io.WriteCloser, error) {
	if path == "" {
		return nil, errors.New("log path is empty")
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return nil, fmt.Errorf("create log directory: %w", err)
	}
	log := &rotatingFile{path: path}
	if err := log.prepare(0); err != nil {
		return nil, err
	}
	return log, nil
}

func (f *rotatingFile) open() error {
	file, err := os.OpenFile(f.path, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return err
	}
	info, err := file.Stat()
	if err != nil {
		file.Close()
		return err
	}
	f.file, f.size = file, info.Size()
	return nil
}

func (f *rotatingFile) prepare(length int) error {
	if f.file == nil {
		if err := f.open(); err != nil {
			return err
		}
	}
	if f.size < maxLogSize && f.size+int64(length) <= maxLogSize {
		return nil
	}
	// Windows 要求先关闭文件，再重命名。失败后下次写入会重新打开日志。
	err := f.file.Close()
	f.file = nil
	if err != nil {
		return err
	}
	if err := os.Rename(f.path, f.path+".1"); err != nil {
		return fmt.Errorf("rotate application log: %w", err)
	}
	return f.open()
}

func (f *rotatingFile) Write(p []byte) (int, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.closed {
		return 0, os.ErrClosed
	}
	written := 0
	for len(p) > 0 {
		length := min(len(p), maxLogSize)
		if err := f.prepare(length); err != nil {
			return written, err
		}
		n, err := f.file.Write(p[:length])
		f.size += int64(n)
		written += n
		if err != nil {
			return written, err
		}
		p = p[n:]
	}
	return written, nil
}

func (f *rotatingFile) Close() error {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.closed = true
	if f.file == nil {
		return nil
	}
	return f.file.Close()
}
