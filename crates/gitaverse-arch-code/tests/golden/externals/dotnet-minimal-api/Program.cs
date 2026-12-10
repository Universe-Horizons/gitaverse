using SendGrid;
using SendGrid.Helpers.Mail;
using StackExchange.Redis;

var builder = WebApplication.CreateBuilder(args);
var app = builder.Build();

var sendGridKey = Environment.GetEnvironmentVariable("SENDGRID_API_KEY") ?? "placeholder-value";
var redis = ConnectionMultiplexer.Connect(Environment.GetEnvironmentVariable("REDIS_CONNECTION") ?? "localhost");

app.MapGet("/health", () => "ok");
var orders = app.MapGroup("/api/orders");
orders.MapGet("/{id}", (string id) => id);
orders.MapPost("/", async (Order order) =>
{
    var client = new SendGridClient(sendGridKey);
    var message = MailHelper.CreateSingleEmail(new EmailAddress("shop@acme.test"), new EmailAddress(order.Email), "Receipt", "Thanks", null);
    await client.SendEmailAsync(message);
    return Results.Created($"/api/orders/{order.Id}", order);
});
// app.MapDelete("/api/orders/{id}", (string id) => id);
var verbatim = @"C:\temp\""quoted"" app.MapGet(""/nope"")";

app.Run();

record Order(string Id, string Email);
