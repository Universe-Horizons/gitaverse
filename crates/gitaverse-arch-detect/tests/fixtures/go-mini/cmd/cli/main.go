// Command cli manages links from a terminal.
package main

import (
	"fmt"
	"os"

	"github.com/spf13/cobra"
)

func main() {
	root := &cobra.Command{Use: "links", Short: "Manage short links"}
	root.AddCommand(&cobra.Command{
		Use:   "add [slug] [target]",
		Short: "Add a link",
		Args:  cobra.ExactArgs(2),
		RunE: func(cmd *cobra.Command, args []string) error {
			fmt.Printf("added %s -> %s\n", args[0], args[1])
			return nil
		},
	})
	if err := root.Execute(); err != nil {
		os.Exit(1)
	}
}
