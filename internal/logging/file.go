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
	mu   sync.Mutex
	path string
	lock *os.File
}

func Open(path string) (io.WriteCloser, error) {
	if path == "" {
		return nil, errors.New("log path is empty")
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return nil, fmt.Errorf("create log directory: %w", err)
	}
	// 多个实例共享日志。锁文件不参与轮转，所有实例始终锁定同一个文件。
	lock, err := os.OpenFile(path+".lock", os.O_CREATE|os.O_RDWR, 0o600)
	if err != nil {
		return nil, err
	}
	log := &rotatingFile{path: path, lock: lock}
	// 启动时就检查可写性，并轮转已满的日志。
	if _, err := log.Write(nil); err != nil {
		lock.Close()
		return nil, err
	}
	return log, nil
}

// 只在持锁期间打开日志。其他实例可能刚刚轮转过文件，Windows 上
// 留着旧句柄还会阻止其他实例重命名文件。
func (f *rotatingFile) writeChunk(p []byte) (int, error) {
	info, err := os.Lstat(f.path)
	switch {
	case errors.Is(err, os.ErrNotExist):
	case err != nil:
		return 0, err
	case !info.Mode().IsRegular():
		return 0, errors.New("application log must be a regular file")
	case info.Size() >= maxLogSize || info.Size()+int64(len(p)) > maxLogSize:
		if err := os.Rename(f.path, f.path+".1"); err != nil {
			return 0, fmt.Errorf("rotate application log: %w", err)
		}
	}
	file, err := os.OpenFile(f.path, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o600)
	if err != nil {
		return 0, err
	}
	n, err := file.Write(p)
	return n, errors.Join(err, file.Close())
}

func (f *rotatingFile) Write(p []byte) (int, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.lock == nil {
		return 0, os.ErrClosed
	}
	if err := lockFile(f.lock); err != nil {
		return 0, err
	}
	defer unlockFile(f.lock)
	written := 0
	for {
		n, err := f.writeChunk(p[:min(len(p), maxLogSize)])
		written += n
		if err != nil || n == len(p) {
			return written, err
		}
		p = p[n:]
	}
}

func (f *rotatingFile) Close() error {
	f.mu.Lock()
	defer f.mu.Unlock()
	if f.lock == nil {
		return os.ErrClosed
	}
	err := f.lock.Close()
	f.lock = nil
	return err
}
