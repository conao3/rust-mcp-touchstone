set -eu
exchange() {
    echo "$1"
    IFS= read -r line
    case "$line" in *"$2"*) ;; *) exit 23 ;; esac
}
exchange '{"jsonrpc":"2.0","id":"init","method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}' 2024-11-05
if [ "$1" = bad ]; then
    exchange '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' page-2
    exit 0
fi
exchange '{"jsonrpc":"2.0","method":"notifications/initialized"}' unknown
exchange '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' page-2
exchange '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"cursor":"page-2"}}' rpc_error
exchange '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fail"}}' '"isError":true'
exchange '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"rpc_error"}}' -32602
