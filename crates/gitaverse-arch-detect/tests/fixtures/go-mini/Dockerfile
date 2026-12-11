FROM golang:1.23 AS compile
WORKDIR /src
COPY go.mod ./
COPY . .
RUN CGO_ENABLED=0 go build -o /out/server ./cmd/server

FROM gcr.io/distroless/static-debian12
COPY --from=compile /out/server /server
EXPOSE 8080
ENTRYPOINT ["/server"]
