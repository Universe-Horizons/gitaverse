using Microsoft.AspNetCore.Mvc;

namespace Shop.Api.Controllers;

[ApiController]
[Route("api/[controller]")]
public class WebhooksController : ControllerBase
{
    [HttpPost("sendgrid")]
    public IActionResult SendGridEvents() => Ok();

    [HttpGet]
    [Route("status")]
    public IActionResult Status() => Ok();
}
