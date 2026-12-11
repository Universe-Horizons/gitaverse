using SendGrid;
using SendGrid.Helpers.Mail;
using Shop.Core;

var builder = WebApplication.CreateBuilder(args);
var app = builder.Build();

app.MapGet("/health", () => Results.Ok());

app.MapPost("/orders", async (Order order) =>
{
    var client = new SendGridClient(Environment.GetEnvironmentVariable("SENDGRID_API_KEY"));
    var mail = MailHelper.CreateSingleEmail(
        new EmailAddress("shop@example.com"), new EmailAddress(order.Email),
        "Your order", $"Order {order.Id}", null);
    await client.SendEmailAsync(mail);
    return Results.Created($"/orders/{order.Id}", order);
});

app.Run();
