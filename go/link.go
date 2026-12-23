package liquid

// #cgo darwin,arm64 LDFLAGS: ${SRCDIR}/lib/darwin_arm64.a
// #cgo darwin,amd64 LDFLAGS: ${SRCDIR}/lib/darwin_amd64.a
// #cgo linux,arm64 LDFLAGS: ${SRCDIR}/lib/linux_arm64.a -lm
// #cgo linux,amd64 LDFLAGS: ${SRCDIR}/lib/linux_amd64.a -lm
// #cgo windows,amd64 LDFLAGS: ${SRCDIR}/lib/windows_amd64.a
import "C"
