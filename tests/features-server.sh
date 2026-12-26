set -eu
read_line() { IFS= read -r line; case "$line" in *"$1"*) ;; *) exit 21 ;; esac; }
read_line '"method":"initialize"'
case "$line" in *'"elicitation":{}'*) elicitation=yes ;; *) elicitation=no ;; esac
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","serverInfo":{"name":"fixture","version":"1"},"capabilities":{"tools":{},"resources":{"subscribe":true}}}}'
read_line notifications/initialized
read_line tools/list
if [ "$1" = bad ]; then type=array; else type=object; fi
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"count","description":"test","inputSchema":{"type":"object","additionalProperties":false},"outputSchema":{"type":"object","properties":{"n":{"type":"integer"}},"required":["n"]}},{"name":"other","description":"test","inputSchema":{"type":"object","additionalProperties":false},"outputSchema":{"type":"'$type'"}}]}}'
read_line resources/list
if [ "$1" = bad ]; then
    echo '{"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":"file:///a"}}'
fi
echo '{"jsonrpc":"2.0","id":3,"result":{"resources":[{"name":"a","uri":"file:///a"}]}}'
read_line resources/subscribe
if [ "$1" = bad ]; then
    echo '{"jsonrpc":"2.0","id":4,"error":{"code":-32603,"message":"unavailable"}}'
    call=5
else
    echo '{"jsonrpc":"2.0","id":4,"result":{}}'
    echo '{"jsonrpc":"2.0","method":"notifications/resources/updated","params":{"uri":"file:///a"}}'
    read_line resources/unsubscribe
    echo '{"jsonrpc":"2.0","id":5,"result":{}}'
    call=6
fi
read_line '"arguments":{"x":1}'
if [ "$1" = bad ]; then
    echo '{"jsonrpc":"2.0","id":"ask","method":"elicitation/create","params":{"message":"Name?","requestedSchema":{"type":"object","properties":{"name":{"type":"array"}}}}}'
    read_line '"id":"ask"'
    echo '{"jsonrpc":"2.0","id":5,"result":{"content":[{"type":"text","text":"one"}],"structuredContent":{"n":"one"}}}'
else
    if [ "$elicitation" = yes ] || [ "$1" = unnegotiated ]; then
        echo '{"jsonrpc":"2.0","id":"ask","method":"elicitation/create","params":{"message":"Name?","requestedSchema":{"type":"object","properties":{"name":{"type":"string"}}}}}'
        if [ "$elicitation" = yes ]; then read_line '"action":"decline"'; else read_line -32601; fi
    fi
    echo '{"jsonrpc":"2.0","id":6,"result":{"content":[{"type":"text","text":"{\"n\":1}"}],"structuredContent":{"n":1}}}'
fi
read_line tools/call
echo '{"jsonrpc":"2.0","id":'$((call + 1))',"error":{"code":-32602,"message":"missing name"}}'
if read -r line; then exit 22; fi
