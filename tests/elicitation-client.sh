set -eu
exchange() {
    echo "$1"
    IFS= read -r line
    case "$line" in *"$2"*) ;; *) exit 23 ;; esac
}
exchange '{"jsonrpc":"2.0","id":"init","method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{"elicitation":{}},"clientInfo":{"name":"fixture","version":"1"}}}' 2025-06-18
exchange '{"jsonrpc":"2.0","method":"notifications/initialized"}' unknown
IFS= read -r line
case "$line" in *elicitation/create*) ;; *) exit 24 ;; esac
exchange '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' page-2
exchange '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"cursor":"page-2"}}' rpc_error
exchange '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fail"}}' '"isError":true'
exchange '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"rpc_error"}}' -32602
case "$1" in
    good) echo '{"jsonrpc":"2.0","id":"touchstone-elicitation","result":{"action":"accept","content":{"name":"x"}}}' ;;
    bad) echo '{"jsonrpc":"2.0","id":"touchstone-elicitation","result":{"action":"accept","content":{"name":1}}}' ;;
    refuse) echo '{"jsonrpc":"2.0","id":"touchstone-elicitation","error":{"code":-32601,"message":"Method not found"}}' ;;
esac
