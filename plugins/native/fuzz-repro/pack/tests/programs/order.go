package main

import (
	"fmt"
	"io"
	"os"
	"strings"
)

func Third(line string) string {
	return strings.Split(line, ",")[2]
}

func main() {
	data, _ := io.ReadAll(os.Stdin)
	for _, line := range strings.Split(strings.TrimSpace(string(data)), "\n") {
		fmt.Println(Third(line))
	}
}
