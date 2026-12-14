//go:build darwin || linux

package logging

import (
	"os"

	"golang.org/x/sys/unix"
)

func lockFile(file *os.File) error {
	return flock(file, unix.LOCK_EX)
}

func unlockFile(file *os.File) error {
	return flock(file, unix.LOCK_UN)
}

func flock(file *os.File, mode int) error {
	for {
		err := unix.Flock(int(file.Fd()), mode)
		if err != unix.EINTR {
			return err
		}
	}
}
